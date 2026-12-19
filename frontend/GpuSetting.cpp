/*
 * GpuSetting: see GpuSetting.h.
 *
 * about:settings is Ladybird's page and has no place for a setting of ours, so
 * the card is added to its Advanced tab by script. The settings page lists the
 * GPUs from sysfs, which wakes none of them; Vulkan is asked only when GPU
 * painting is on. A GPU that was chosen and is not there, or that fails, is
 * never swapped for another: the others may be in use, for models say.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#include "GpuSetting.h"

#include <AK/ByteString.h>
#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/JsonValue.h>
#include <AK/QuickSort.h>
#include <AK/Vector.h>
#include <LibCore/DirIterator.h>
#include <LibCore/Directory.h>
#include <LibCore/File.h>

#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#if !defined(AK_OS_MACOS)
#    define VK_NO_PROTOTYPES
#    include <dlfcn.h>
#    include <vulkan/vulkan.h>
#endif

namespace Tetron::GpuSetting {

static constexpr auto message_prefix = "tetron-ladybird-gpu:"sv;

struct Gpu {
    Gfx::GpuDeviceIdentity identity;
    ByteString name;
    ByteString address;
    bool integrated { false };
};

static ByteString s_requested { "off" };
static Vector<Gpu> s_gpus;
static Optional<Gfx::GpuDeviceIdentity> s_device;
static ByteString s_problem;

// $XDG_CONFIG_HOME or ~/.config, as for the bookmarks (ui/src/bookmarks.rs).
static Optional<ByteString> config_directory()
{
    if (auto const* config = getenv("XDG_CONFIG_HOME"); config && *config)
        return ByteString::formatted("{}/tetron-ladybird", config);
    if (auto const* home = getenv("HOME"); home && *home)
        return ByteString::formatted("{}/.config/tetron-ladybird", home);
    return {};
}

static ByteString read_line(ByteString const& path)
{
    auto file = Core::File::open(path, Core::File::OpenMode::Read);
    if (file.is_error())
        return {};
    auto bytes = file.value()->read_until_eof();
    if (bytes.is_error())
        return {};
    return StringView { bytes.value() }.trim_whitespace();
}

// A PCI address, such as 0000:01:00.0.
static bool is_address(StringView value)
{
    if (value.length() != 12 || value[4] != ':' || value[7] != ':' || value[10] != '.')
        return false;
    for (size_t i = 0; i < value.length(); ++i) {
        if (i != 4 && i != 7 && i != 10 && !is_ascii_hex_digit(value[i]))
            return false;
    }
    return true;
}

// "off", "auto" or an address; anything else is off.
static ByteString canonical(StringView value)
{
    if (value == "auto"sv || value == "on"sv || value == "1"sv)
        return "auto";
    if (is_address(value))
        return ByteString { value }.to_lowercase();
    return "off";
}

static ByteString saved()
{
    auto dir = config_directory();
    if (!dir.has_value())
        return "off";
    return canonical(read_line(ByteString::formatted("{}/gpu", *dir)));
}

static ErrorOr<void> save(StringView value)
{
    auto dir = config_directory();
    if (!dir.has_value())
        return Error::from_string_literal("no config directory");
    TRY(Core::Directory::create(*dir, Core::Directory::CreateDirectories::Yes));
    auto file = TRY(Core::File::open(ByteString::formatted("{}/gpu", *dir), Core::File::OpenMode::Write));
    auto line = ByteString::formatted("{}\n", value);
    return file->write_until_depleted(line.view().bytes());
}

#if !defined(AK_OS_MACOS)
// The GPUs Vulkan can use, with what the Compositor identifies each one by.
static Vector<Gpu> vulkan_gpus()
{
    Vector<Gpu> gpus;
    auto* library = dlopen("libvulkan.so.1", RTLD_NOW | RTLD_LOCAL);
    if (!library)
        return gpus;
    auto get_proc = reinterpret_cast<PFN_vkGetInstanceProcAddr>(dlsym(library, "vkGetInstanceProcAddr"));
    if (!get_proc)
        return gpus;
    auto create_instance = reinterpret_cast<PFN_vkCreateInstance>(get_proc(nullptr, "vkCreateInstance"));
    VkApplicationInfo application {};
    application.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO;
    application.apiVersion = VK_API_VERSION_1_1;
    VkInstanceCreateInfo info {};
    info.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
    info.pApplicationInfo = &application;
    VkInstance instance {};
    if (!create_instance || create_instance(&info, nullptr, &instance) != VK_SUCCESS)
        return gpus;

#    define VULKAN(name) auto name = reinterpret_cast<PFN_##name>(get_proc(instance, #name))
    VULKAN(vkEnumeratePhysicalDevices);
    VULKAN(vkEnumerateDeviceExtensionProperties);
    VULKAN(vkGetPhysicalDeviceProperties2);
    VULKAN(vkDestroyInstance);
#    undef VULKAN

    u32 count = 0;
    vkEnumeratePhysicalDevices(instance, &count, nullptr);
    Vector<VkPhysicalDevice> devices;
    devices.resize(count);
    vkEnumeratePhysicalDevices(instance, &count, devices.data());
    for (auto device : devices) {
        u32 extension_count = 0;
        vkEnumerateDeviceExtensionProperties(device, nullptr, &extension_count, nullptr);
        Vector<VkExtensionProperties> extensions;
        extensions.resize(extension_count);
        vkEnumerateDeviceExtensionProperties(device, nullptr, &extension_count, extensions.data());
        bool has_address = any_of(extensions, [](auto const& extension) {
            return StringView { extension.extensionName, strlen(extension.extensionName) } == VK_EXT_PCI_BUS_INFO_EXTENSION_NAME;
        });

        VkPhysicalDevicePCIBusInfoPropertiesEXT pci {};
        pci.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PCI_BUS_INFO_PROPERTIES_EXT;
        VkPhysicalDeviceIDProperties id {};
        id.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ID_PROPERTIES;
        id.pNext = has_address ? &pci : nullptr;
        VkPhysicalDeviceProperties2 properties {};
        properties.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2;
        properties.pNext = &id;
        vkGetPhysicalDeviceProperties2(device, &properties);
        // A software renderer is not a GPU.
        if (properties.properties.deviceType == VK_PHYSICAL_DEVICE_TYPE_CPU)
            continue;

        Gpu gpu;
        // The same bytes as Gfx::gpu_device_identity_of().
        gpu.identity.bytes.append(id.deviceUUID, VK_UUID_SIZE);
        gpu.identity.bytes.append(id.driverUUID, VK_UUID_SIZE);
        gpu.name = properties.properties.deviceName;
        if (has_address)
            gpu.address = ByteString::formatted("{:04x}:{:02x}:{:02x}.{:x}", pci.pciDomain, pci.pciBus, pci.pciDevice, pci.pciFunction);
        gpu.integrated = properties.properties.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU;
        gpus.append(move(gpu));
    }
    vkDestroyInstance(instance, nullptr);
    // The library stays loaded: drivers do not all survive being unloaded.
    return gpus;
}
#endif

bool start()
{
    auto const* environment = getenv("TETRON_LADYBIRD_GPU");
    s_requested = environment && *environment ? canonical({ environment, strlen(environment) }) : saved();
    if (s_requested == "off"sv)
        return false;
#if defined(AK_OS_MACOS)
    return true;
#else
    s_gpus = vulkan_gpus();
    for (auto const& gpu : s_gpus) {
        if (s_requested == "auto"sv ? gpu.integrated : gpu.address == s_requested) {
            s_device = gpu.identity;
            return true;
        }
    }
    if (s_requested == "auto"sv)
        return true;
    s_problem = ByteString::formatted("GPU {} is not available to Vulkan", s_requested);
    warnln("tetron-ladybird: {}, painting on the CPU", s_problem);
    return false;
#endif
}

Optional<Gfx::GpuDeviceIdentity> device()
{
    return s_device;
}

// The display controllers on the PCI bus, by address. Other GPUs (Raspberry
// Pi, say) are reached with "Automatic".
static JsonArray pci_gpus()
{
    JsonArray list;
#if defined(AK_OS_LINUX)
    static constexpr auto root = "/sys/bus/pci/devices"sv;
    Vector<ByteString> addresses;
    Core::DirIterator devices(root, Core::DirIterator::SkipDots);
    while (devices.has_next()) {
        auto address = devices.next_path();
        if (read_line(ByteString::formatted("{}/{}/class", root, address)).starts_with("0x03"sv))
            addresses.append(move(address));
    }
    quick_sort(addresses);
    for (auto const& address : addresses) {
        auto vendor = read_line(ByteString::formatted("{}/{}/vendor", root, address));
        auto name = vendor == "0x8086"sv ? "Intel"sv : vendor == "0x10de"sv ? "NVIDIA"sv : vendor == "0x1002"sv ? "AMD"sv : "GPU"sv;
        // NVIDIA's driver names the model.
        ByteString model;
        auto information = read_line(ByteString::formatted("/proc/driver/nvidia/gpus/{}/information", address));
        for (auto line : information.view().lines()) {
            if (line.starts_with("Model:"sv))
                model = line.substring_view(6).trim_whitespace();
        }
        auto label = ByteString::formatted("{} ({})", model.is_empty() ? ByteString { name } : model, address);
        JsonObject gpu;
        gpu.set("value"sv, String::from_byte_string(address).release_value_but_fixme_should_propagate_errors());
        gpu.set("label"sv, String::from_byte_string(label).release_value_but_fixme_should_propagate_errors());
        list.must_append(move(gpu));
    }
#endif
    return list;
}

String settings_script()
{
    JsonObject data;
    data.set("gpus"sv, pci_gpus());
    data.set("value"sv, String::from_byte_string(saved()).release_value_but_fixme_should_propagate_errors());
    return MUST(String::formatted(
        "(()=>{{const tab=document.querySelector('#tab-advanced');"
        "if(!tab||document.querySelector('#tetron-gpu'))return;const data={};"
        // In cell fonts the section names are a little wider than the sidebar.
        // Its scrollbar then lay over the last one, Advanced, and took the
        // clicks. In a narrow terminal, where the sections are a row, they
        // wrap instead of running off the right edge.
        "const css=new CSSStyleSheet();css.replaceSync('.tab-bar{{overflow:hidden!important;flex-wrap:wrap!important}}');"
        "document.adoptedStyleSheets=[...document.adoptedStyleSheets,css];"
        "tab.insertAdjacentHTML('afterbegin',"
        "'<h3 class=\"card-title\">tetron-ladybird</h3><div class=\"card\"><div class=\"card-body\">"
        "<div class=\"card-group inline-container control-row\"><label for=\"tetron-gpu\">"
        "<p>GPU painting</p><p class=\"description\">Paint pages on a GPU. Off keeps the GPUs free. "
        "Takes effect at the next start.</p><p class=\"description\" id=\"tetron-gpu-state\"></p></label>"
        "<select id=\"tetron-gpu\"></select></div></div></div>');"
        "const list=document.querySelector('#tetron-gpu');"
        "list.add(new Option('Off','off'));list.add(new Option('Automatic (integrated first)','auto'));"
        "for(const g of data.gpus)list.add(new Option(g.label,g.value));"
        "if(![...list.options].some(o=>o.value===data.value))list.add(new Option(data.value+' (not found)',data.value));"
        "list.value=data.value;"
        "list.addEventListener('change',()=>alert('{}'+list.value))}})()",
        data.serialized(), message_prefix));
}

// Whether a render node can be opened: it takes the render group, or a login
// on the console.
static bool can_open_gpu()
{
#if defined(AK_OS_LINUX)
    for (int node = 128; node < 136; ++node) {
        if (access(ByteString::formatted("/dev/dri/renderD{}", node).characters(), R_OK | W_OK) == 0)
            return true;
    }
    return false;
#else
    return true;
#endif
}

String state_script(Optional<Gfx::GpuDeviceIdentity> const& painting_on)
{
    ByteString state = "This run: CPU.";
    if (painting_on.has_value()) {
        state = "This run: GPU.";
        for (auto const& gpu : s_gpus) {
            if (gpu.identity == *painting_on)
                state = ByteString::formatted("This run: {}.", gpu.name);
        }
    } else if (!s_problem.is_empty()) {
        state = ByteString::formatted("This run: CPU. {}.", s_problem);
    } else if (s_requested != "off"sv) {
        state = "This run: CPU. The GPU could not be used, see ~/.local/state/tetron-ladybird/log.";
    }
    if (!can_open_gpu())
        state = ByteString::formatted("{} No access to /dev/dri/renderD*: add your user to the render group and log in again.", state);
    JsonValue value { String::from_byte_string(state).release_value_but_fixme_should_propagate_errors() };
    return MUST(String::formatted(
        "(()=>{{const e=document.querySelector('#tetron-gpu-state');if(e)e.textContent={};}})()",
        value.serialized()));
}

bool save_from_message(StringView message)
{
    if (!message.starts_with(message_prefix))
        return false;
    if (auto result = save(canonical(message.substring_view(message_prefix.length()))); result.is_error())
        warnln("tetron-ladybird: cannot save the GPU setting: {}", result.error());
    return true;
}

}
