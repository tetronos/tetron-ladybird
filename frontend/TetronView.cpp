/*
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */

#include <LibCore/EventLoop.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/SharedImageBuffer.h>
#include <LibWebCommon/Page/InputEvent.h>
#include <LibWebView/Application.h>
#include <LibWebView/PageBackingStores.h>
#include <LibWebView/URL.h>

#include "TetronView.h"

namespace Tetron {

using Web::UIEvents::KeyCode;
using Web::UIEvents::KeyModifier;
using Web::UIEvents::MouseButton;

// The viewport the UI asks for: page size in device pixels and the ratio.
static Web::DevicePixelSize ui_viewport(tetron_ui* ui, double& ratio)
{
    u32 width = 0, height = 0;
    tetron_ui_viewport(ui, &width, &height, &ratio);
    return { max(width, 1u), max(height, 1u) };
}

NonnullOwnPtr<TetronView> TetronView::create(Core::AnonymousBuffer theme, tetron_ui* ui)
{
    double ratio = 1.0;
    auto size = ui_viewport(ui, ratio);
    auto view = adopt_own(*new TetronView(move(theme), size, ui));
    view->m_device_pixel_ratio = ratio;
    view->initialize_tab(Web::HTML::VisibilityState::Visible);
    // Frames must be in CPU memory: the UI samples their pixels.
    view->set_presents_from_cpu_memory(true);
    return view;
}

TetronView::TetronView(Core::AnonymousBuffer theme, Web::DevicePixelSize viewport_size, tetron_ui* ui)
    : HeadlessWebView(move(theme), viewport_size)
    , m_ui(ui)
{
    on_title_change = [this](Utf16String const& title) {
        m_title = title.to_utf8().to_byte_string();
        send_page_state();
    };
    on_url_change = [this](URL::URL const&) { send_page_state(); };
    on_loading_state_change = [this](bool loading) {
        m_loading = loading;
        send_page_state();
    };
    on_load_finish = [this](URL::URL const&) { send_page_state(); };
    on_link_hover = [this](URL::URL const& url) {
        tetron_ui_hovered_link(m_ui, 0, url.serialize().to_byte_string().characters());
    };
    on_link_unhover = [this] { tetron_ui_hovered_link(m_ui, 0, nullptr); };
    on_request_alert = [this](Utf16String const& message) {
        // Dialogs get proper UI later; for now show the text and dismiss.
        auto text = ByteString::formatted("alert: {}", message.to_utf8());
        tetron_ui_notice(m_ui, text.characters());
        alert_closed();
    };
}

void TetronView::send_page_state()
{
    auto url = this->url().serialize().to_byte_string();
    bool back = !session_history_traversal_items(-1).is_empty();
    bool forward = !session_history_traversal_items(1).is_empty();
    tetron_ui_page_state(m_ui, 0, url.characters(), m_title.characters(), m_loading, back, forward);
}

void TetronView::did_accept_presented_backing_store(i32, Gfx::IntRect)
{
    // Several presentations can arrive before the event loop is idle again:
    // send the latest one once.
    if (m_frame_scheduled)
        return;
    m_frame_scheduled = true;
    Core::deferred_invoke([weak_this = make_weak_ptr<TetronView>()] {
        if (!weak_this)
            return;
        weak_this->m_frame_scheduled = false;
        weak_this->send_frame();
    });
}

void TetronView::send_frame()
{
    auto frame = backing_stores().displayed_frame();
    if (!frame.has_value() || !frame->shared_image_buffer)
        return;
    auto bitmap = frame->shared_image_buffer->bitmap_if_present();
    if (!bitmap)
        return;
    // The UI reads BGRA; convert the rare RGBA frame.
    if (bitmap->format() == Gfx::BitmapFormat::RGBA8888) {
        auto size = bitmap->size();
        Vector<u8> pixels;
        pixels.resize(size.width() * size.height() * 4);
        for (int y = 0; y < size.height(); ++y) {
            auto const* row = reinterpret_cast<u8 const*>(bitmap->scanline(y));
            for (int x = 0; x < size.width(); ++x) {
                auto* out = &pixels[(y * size.width() + x) * 4];
                out[0] = row[x * 4 + 2];
                out[1] = row[x * 4 + 1];
                out[2] = row[x * 4 + 0];
                out[3] = row[x * 4 + 3];
            }
        }
        tetron_ui_frame(m_ui, 0, pixels.data(), size.width(), size.height(), size.width() * 4);
        return;
    }
    tetron_ui_frame(m_ui, 0, reinterpret_cast<u8 const*>(bitmap->scanline(0)), bitmap->width(), bitmap->height(), bitmap->pitch());
}

void TetronView::apply_viewport()
{
    double ratio = 1.0;
    auto size = ui_viewport(m_ui, ratio);
    m_device_pixel_ratio = ratio;
    reset_viewport_size(size);
}

static KeyModifier modifiers(u32 bits)
{
    unsigned mods = KeyModifier::Mod_None;
    if (bits & TETRON_MOD_SHIFT)
        mods |= KeyModifier::Mod_Shift;
    if (bits & TETRON_MOD_ALT)
        mods |= KeyModifier::Mod_Alt;
    if (bits & TETRON_MOD_CTRL)
        mods |= KeyModifier::Mod_Ctrl;
    if (bits & TETRON_MOD_SUPER)
        mods |= KeyModifier::Mod_Super;
    return static_cast<KeyModifier>(mods);
}

static MouseButton button(i32 value)
{
    switch (value) {
    case TETRON_BUTTON_LEFT:
        return MouseButton::Primary;
    case TETRON_BUTTON_RIGHT:
        return MouseButton::Secondary;
    case TETRON_BUTTON_MIDDLE:
        return MouseButton::Middle;
    default:
        return MouseButton::None;
    }
}

// Ladybird key code and the code point to insert for a UI key message.
static KeyCode key_code(i32 key, u32 code_point)
{
    switch (key) {
    case TETRON_KEY_UP:
        return KeyCode::Key_Up;
    case TETRON_KEY_DOWN:
        return KeyCode::Key_Down;
    case TETRON_KEY_LEFT:
        return KeyCode::Key_Left;
    case TETRON_KEY_RIGHT:
        return KeyCode::Key_Right;
    case TETRON_KEY_BACKSPACE:
        return KeyCode::Key_Backspace;
    case TETRON_KEY_ENTER:
        return KeyCode::Key_Return;
    case TETRON_KEY_TAB:
        return KeyCode::Key_Tab;
    case TETRON_KEY_ESCAPE:
        return KeyCode::Key_Escape;
    case TETRON_KEY_DELETE:
        return KeyCode::Key_Delete;
    case TETRON_KEY_HOME:
        return KeyCode::Key_Home;
    case TETRON_KEY_END:
        return KeyCode::Key_End;
    case TETRON_KEY_PAGE_UP:
        return KeyCode::Key_PageUp;
    case TETRON_KEY_PAGE_DOWN:
        return KeyCode::Key_PageDown;
    default:
        return Web::UIEvents::code_point_to_key_code(code_point);
    }
}

void TetronView::handle_message(tetron_msg const& msg)
{
    Gfx::IntPoint position { msg.x, msg.y };
    auto mouse = [&](Web::MouseEvent::Type type, MouseButton pressed, MouseButton held) {
        Web::MouseEvent event {};
        event.type = type;
        event.position = position.to_type<Web::DevicePixels>();
        event.screen_position = event.position;
        event.button = pressed;
        event.buttons = held;
        event.modifiers = modifiers(msg.modifiers);
        event.click_count = 1;
        enqueue_input_event(move(event));
    };

    switch (msg.kind) {
    case TETRON_MSG_NAVIGATE:
        if (auto url = WebView::sanitize_url(StringView { msg.text, strlen(msg.text) }, WebView::Application::settings().search_engine_settings().engine); url.has_value())
            load_from_browser_ui(*url);
        break;
    case TETRON_MSG_HISTORY:
        traverse_the_history_by_delta(msg.a);
        break;
    case TETRON_MSG_RELOAD:
        reload();
        break;
    case TETRON_MSG_STOP:
        stop_loading();
        break;
    case TETRON_MSG_KEY: {
        auto code_point = static_cast<u32>(msg.a);
        Web::KeyEvent event {};
        event.key = key_code(msg.b, code_point);
        event.modifiers = modifiers(msg.modifiers);
        event.code_point = msg.b == TETRON_KEY_NONE ? code_point : 0;
        event.type = Web::KeyEvent::Type::KeyDown;
        event.should_insert_text = event.code_point != 0 && !(msg.modifiers & (TETRON_MOD_CTRL | TETRON_MOD_ALT));
        enqueue_input_event(event);
        event.type = Web::KeyEvent::Type::KeyUp;
        event.should_insert_text = false;
        enqueue_input_event(move(event));
        break;
    }
    case TETRON_MSG_MOUSE_DOWN:
        mouse(Web::MouseEvent::Type::MouseDown, button(msg.a), button(msg.a));
        break;
    case TETRON_MSG_MOUSE_UP:
        mouse(Web::MouseEvent::Type::MouseUp, button(msg.a), MouseButton::None);
        break;
    case TETRON_MSG_MOUSE_MOVE:
        mouse(Web::MouseEvent::Type::MouseMove, MouseButton::None, button(msg.a));
        break;
    case TETRON_MSG_WHEEL: {
        Web::MouseEvent event {};
        event.type = Web::MouseEvent::Type::MouseWheel;
        event.position = position.to_type<Web::DevicePixels>();
        event.screen_position = event.position;
        event.modifiers = modifiers(msg.modifiers);
        event.wheel_delta_x = msg.a;
        event.wheel_delta_y = msg.b;
        event.wheel_tick_120ths_x = Web::wheel_tick_120ths_from_pixel_delta(event.wheel_delta_x, Web::WheelDeltaPrecision::Discrete);
        event.wheel_tick_120ths_y = Web::wheel_tick_120ths_from_pixel_delta(event.wheel_delta_y, Web::WheelDeltaPrecision::Discrete);
        event.wheel_delta_precision = Web::WheelDeltaPrecision::Discrete;
        enqueue_input_event(move(event));
        break;
    }
    case TETRON_MSG_PASTE:
        commit_text_from_input_method(Utf16String::from_utf8(StringView { msg.text, strlen(msg.text) }));
        break;
    case TETRON_MSG_RESIZE:
        apply_viewport();
        break;
    default:
        break;
    }
}

}
