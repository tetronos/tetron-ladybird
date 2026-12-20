# tetron-ladybird: C++ engine adapter (frontend/) linked with the Rust terminal
# UI (ui/) against an installed Ladybird (scripts/ladybird-build.sh installs it
# to build/ladybird-prefix). Build: scripts/build.sh
cmake_minimum_required(VERSION 3.25)
project(tetron-ladybird LANGUAGES C CXX)

# Same language level and the ABI-relevant flags Ladybird builds with
# (ladybird/Meta/CMake/compile_options.cmake).
set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
add_compile_options(-fno-exceptions -fsigned-char -Wall -Wextra
    -Wno-unqualified-std-cast-call -Wno-user-defined-literals -Wno-invalid-offsetof
    -Wno-implicit-const-int-float-conversion -Wno-unused-parameter -Wno-unknown-warning-option)
# CPU baseline, the same as Ladybird's LADYBIRD_BASELINE_CPU_TARGET (set by
# scripts/ladybird-build.sh), so the release runs on any machine of its arch.
if (APPLE AND CMAKE_SYSTEM_PROCESSOR STREQUAL "arm64")
    add_compile_options(-mcpu=apple-m1)
elseif (CMAKE_SYSTEM_PROCESSOR MATCHES "^(aarch64|arm64)$")
    add_compile_options(-march=armv8.2-a)
elseif (CMAKE_SYSTEM_PROCESSOR MATCHES "^(x86_64|amd64|AMD64)$")
    add_compile_options(-march=x86-64-v2)
endif()

# Ladybird's exported package names OpenSSL::Crypto and (not on Apple)
# Vulkan::Headers but does not load them; find them first, from Ladybird's
# vcpkg tree. The triplet (x64-linux-dynamic, arm64-linux-dynamic, ...) is the
# one Ladybird's build chose.
load_cache("${CMAKE_SOURCE_DIR}/ladybird/Build/release" READ_WITH_PREFIX LADYBIRD_ VCPKG_TARGET_TRIPLET)
if (NOT LADYBIRD_VCPKG_TARGET_TRIPLET)
    message(FATAL_ERROR "No VCPKG_TARGET_TRIPLET in ladybird/Build/release/CMakeCache.txt; run scripts/ladybird-build.sh")
endif()
list(APPEND CMAKE_PREFIX_PATH "${CMAKE_SOURCE_DIR}/ladybird/Build/release/vcpkg_installed/${LADYBIRD_VCPKG_TARGET_TRIPLET}")
find_package(OpenSSL REQUIRED)
if (NOT APPLE)
    find_package(VulkanHeaders CONFIG REQUIRED)
endif()
find_package(Lagom REQUIRED)

# The Rust UI as a static library, built by cargo into ui/target.
set(TETRON_UI_LIB "${CMAKE_SOURCE_DIR}/ui/target/release/libtetron_term.a")
file(GLOB_RECURSE TETRON_UI_SOURCES CONFIGURE_DEPENDS "${CMAKE_SOURCE_DIR}/ui/src/*.rs")
add_custom_command(
    OUTPUT "${TETRON_UI_LIB}"
    COMMAND cargo build --release --manifest-path "${CMAKE_SOURCE_DIR}/ui/Cargo.toml"
    DEPENDS ${TETRON_UI_SOURCES} "${CMAKE_SOURCE_DIR}/ui/Cargo.toml"
    WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}/ui"
    COMMENT "cargo build (ui)"
    VERBATIM
)
add_custom_target(tetron_ui_build DEPENDS "${TETRON_UI_LIB}")
add_library(tetron_ui STATIC IMPORTED)
set_target_properties(tetron_ui PROPERTIES IMPORTED_LOCATION "${TETRON_UI_LIB}")
add_dependencies(tetron_ui tetron_ui_build)

add_executable(tetron-ladybird
    frontend/main.cpp
    frontend/Browser.cpp
    frontend/Dump.cpp
    frontend/History.cpp
    frontend/GpuSetting.cpp
    frontend/ScreenShare.cpp
    frontend/Suggest.cpp
    frontend/SearchEngine.cpp
    frontend/TetronView.cpp
)
# Headers straight from Ladybird's source and build trees, as its own targets
# use them: the installed header set misses some (generated Export.h files,
# Services headers). BEFORE puts them ahead of the installed copies.
set(LADYBIRD_SOURCE "${CMAKE_SOURCE_DIR}/ladybird")
set(LADYBIRD_BUILD "${CMAKE_SOURCE_DIR}/ladybird/Build/release")
target_include_directories(tetron-ladybird BEFORE PRIVATE
    frontend
    "${LADYBIRD_SOURCE}" "${LADYBIRD_SOURCE}/Libraries" "${LADYBIRD_SOURCE}/Services"
    "${LADYBIRD_BUILD}" "${LADYBIRD_BUILD}/Libraries" "${LADYBIRD_BUILD}/Services"
)
target_link_libraries(tetron-ladybird PRIVATE
    Lagom::AK Lagom::Core Lagom::Gfx Lagom::Main Lagom::URL Lagom::IPC Lagom::GC
    Lagom::JS Lagom::Unicode Lagom::Threading Lagom::FileSystem Lagom::Requests
    Lagom::Compositing Lagom::ImageDecoderClient
    Lagom::Web Lagom::WebCommon Lagom::WebView Lagom::Database Lagom::HTTP
    tetron_ui pthread dl m
)
# GpuSetting asks Vulkan, loaded at run time, which GPUs there are.
if (NOT APPLE)
    target_link_libraries(tetron-ladybird PRIVATE Vulkan::Headers)
endif()

# Installed next to Ladybird's own layout, which Ladybird finds from the
# executable's location. Linux: bin/ beside libexec/ (helper processes) and
# share/Lagom (resources). macOS: helpers are looked up only in the program's
# own directory and resources in ../Resources, so the binary goes into
# Ladybird's bundle, beside WebContent and the rest, and loads the bundled
# libraries from ../lib.
include(GNUInstallDirs)
if (APPLE)
    set_target_properties(tetron-ladybird PROPERTIES INSTALL_RPATH "@executable_path/../lib")
    install(TARGETS tetron-ladybird RUNTIME DESTINATION bundle/Ladybird.app/Contents/MacOS)
else()
    set_target_properties(tetron-ladybird PROPERTIES INSTALL_RPATH "$ORIGIN:$ORIGIN/../lib")
    install(TARGETS tetron-ladybird RUNTIME DESTINATION ${CMAKE_INSTALL_BINDIR})
    # "Play ... in video player": mpv with yt-dlp in a tetron-wm window, beside
    # the binary (tetron-wm is Linux only).
    install(PROGRAMS packaging/tetron-ladybird-play DESTINATION ${CMAKE_INSTALL_BINDIR})
endif()
