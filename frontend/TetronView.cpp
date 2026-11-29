/*
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */

#include <AK/StringBuilder.h>
#include <AK/Utf8View.h>
#include <LibCore/EventLoop.h>
#include <LibGfx/Color.h>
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
    on_load_finish = [this](URL::URL const&) {
        send_page_state();
        schedule_text_request();
    };
    on_accessibility_tree_received = [this](u64 sequence, Vector<WebView::AccessibilityNodeData> nodes) {
        m_whole_tree_pending = false;
        m_tree.update_tree(move(nodes), sequence);
        send_text();
    };
    on_accessibility_tree_changed = [this](u64 base_sequence, u64 sequence, WebView::AccessibilityTreeDelta delta) {
        if (m_whole_tree_pending)
            return;
        // A change that does not fit the tree held: start over from the whole tree.
        if (!m_tree.apply_delta(delta, base_sequence, sequence).has_value()) {
            m_whole_tree_pending = true;
            request_accessibility_tree();
            return;
        }
        send_text();
    };
    m_text_request_timer = Core::Timer::create_single_shot(AK::Duration::from_milliseconds(150), [this] {
        m_whole_tree_pending = true;
        request_accessibility_tree();
    });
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

void TetronView::schedule_text_request()
{
    // At most one request per timer period: a page that presents frames all
    // the time (animation, smooth scrolling) still gets its text refreshed.
    if (!m_text_request_timer->is_active())
        m_text_request_timer->start();
}

// "#rrggbb", "rgb(...)" or "rgba(...)" to 0xRRGGBB; transparent or unknown gives `fallback`.
static u32 parse_color(String const& text, u32 fallback)
{
    auto color = Gfx::Color::from_string(text);
    if (!color.has_value() || color->alpha() < 128)
        return fallback;
    return (color->red() << 16) | (color->green() << 8) | color->blue();
}

void TetronView::send_text()
{
    Vector<tetron_text_char> chars;
    double ratio = m_device_pixel_ratio;

    for (auto id : m_tree.text_leaves_in_order()) {
        auto const* node = m_tree.node(id);
        if (!node || node->character_offsets.is_empty())
            continue;
        // Text for screen readers only (visually hidden, clipped to a pixel).
        if (node->bounds.width() <= 1 || node->bounds.height() <= 1)
            continue;

        // Style: color and background come with the text leaf. A link is an
        // ancestor with role "link".
        u32 fg = parse_color(node->color, 0x000000);
        u32 bg = parse_color(node->background_color, TETRON_NO_BG);
        u32 flags = 0;
        if (node->font_weight.to_number<int>().value_or(400) >= 600)
            flags |= TETRON_TEXT_BOLD;
        if (node->font_style != "normal"sv && !node->font_style.is_empty())
            flags |= TETRON_TEXT_ITALIC;
        if (node->text_decoration.contains("underline"sv))
            flags |= TETRON_TEXT_UNDERLINE;
        for (auto const* up = m_tree.node(node->parent_id); up; up = m_tree.node(up->parent_id)) {
            if (up->role == "link"sv) {
                flags |= TETRON_TEXT_LINK;
                break;
            }
        }

        // One entry per character, at bounds + the character's offset, in
        // device pixels. The line height is the height of the line it is on.
        size_t index = 0;
        size_t line = 0;
        auto const& breaks = node->line_break_character_offsets;
        for (auto code_point : Utf8View { node->name.bytes_as_string_view() }) {
            if (index >= node->character_offsets.size())
                break;
            while (line + 1 < breaks.size() && static_cast<size_t>(breaks[line + 1]) <= index)
                ++line;
            auto offset = node->character_offsets[index++];
            // Spaces are sent too: the UI keeps them between words.
            if (code_point == '\n' || code_point == '\t')
                continue;
            int line_height = line < node->line_heights.size() ? node->line_heights[line] : node->bounds.height();

            tetron_text_char ch {};
            ch.x = static_cast<i32>((node->bounds.x() + offset.x()) * ratio);
            ch.y = static_cast<i32>((node->bounds.y() + offset.y()) * ratio);
            ch.height = max(1, static_cast<i32>(line_height * ratio));
            ch.fg = fg;
            ch.bg = bg;
            ch.flags = flags;
            StringBuilder builder;
            builder.append_code_point(code_point);
            auto utf8 = builder.string_view();
            memcpy(ch.text, utf8.characters_without_null_termination(), min(utf8.length(), sizeof(ch.text) - 1));
            chars.append(ch);
        }
    }

    tetron_ui_page_text(m_ui, 0, chars.data(), chars.size());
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
        // A new frame can show the page scrolled or changed: refresh its text.
        weak_this->schedule_text_request();
    });
}

void TetronView::send_frame()
{
    auto frame = backing_stores().displayed_frame();
    if (!frame.has_value() || !frame->shared_image_buffer) {
        return;
    }
    auto bitmap = frame->shared_image_buffer->bitmap_if_present();
    if (!bitmap) {
        // The request for frames in CPU memory goes to the Compositor only if
        // it already runs; the view can be made before it starts. Send the
        // request again (the setter ignores an unchanged value, hence the toggle).
        set_presents_from_cpu_memory(false);
        set_presents_from_cpu_memory(true);
        return;
    }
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

    // Input can scroll or change the page: refresh its text shortly after.
    if (msg.kind == TETRON_MSG_WHEEL || msg.kind == TETRON_MSG_KEY || msg.kind == TETRON_MSG_MOUSE_UP || msg.kind == TETRON_MSG_RESIZE)
        schedule_text_request();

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
        // Key events can not be copied: make the press and the release.
        auto code_point = static_cast<u32>(msg.a);
        auto key_event = [&](Web::KeyEvent::Type type) {
            Web::KeyEvent event {};
            event.type = type;
            event.key = key_code(msg.b, code_point);
            event.modifiers = modifiers(msg.modifiers);
            event.code_point = msg.b == TETRON_KEY_NONE ? code_point : 0;
            event.should_insert_text = type == Web::KeyEvent::Type::KeyDown && event.code_point != 0
                && !(msg.modifiers & (TETRON_MOD_CTRL | TETRON_MOD_ALT));
            return event;
        };
        enqueue_input_event(key_event(Web::KeyEvent::Type::KeyDown));
        enqueue_input_event(key_event(Web::KeyEvent::Type::KeyUp));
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
