# tetron-ladybird: C++ engine adapter (frontend/) linked with the Rust terminal
# UI (ui/) against an installed Ladybird (scripts/ladybird-build.sh installs it
# to build/ladybird-prefix). Build: scripts/build.sh
cmake_minimum_required(VERSION 3.25)
project(tetron-ladybird LANGUAGES C CXX)

# Same language level and the ABI-relevant flags Ladybird builds with
# (ladybird/Meta/CMake/compile_options.cmake).
set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
add_compile_options(-fno-exceptions -fsigned-char -march=x86-64-v2 -Wall -Wextra
    -Wno-unqualified-std-cast-call -Wno-user-defined-literals -Wno-invalid-offsetof
    -Wno-implicit-const-int-float-conversion -Wno-unused-parameter -Wno-unknown-warning-option)

# Ladybird's exported package names OpenSSL::Crypto and Vulkan::Headers but
# does not load them; find them first, from Ladybird's vcpkg tree.
list(APPEND CMAKE_PREFIX_PATH "${CMAKE_SOURCE_DIR}/ladybird/Build/release/vcpkg_installed/x64-linux-dynamic")
find_package(OpenSSL REQUIRED)
find_package(VulkanHeaders CONFIG REQUIRED)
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
    Lagom::Web Lagom::WebCommon Lagom::WebView
    tetron_ui pthread dl m
)

# Installed next to Ladybird's own layout: bin/ beside libexec/ (helper
# processes) and share/Lagom (resources), which Ladybird finds from the
# executable's location.
include(GNUInstallDirs)
set_target_properties(tetron-ladybird PROPERTIES INSTALL_RPATH "$ORIGIN:$ORIGIN/../lib")
install(TARGETS tetron-ladybird RUNTIME DESTINATION ${CMAKE_INSTALL_BINDIR})
# "Play ... in video player": mpv with yt-dlp, beside the binary.
install(PROGRAMS packaging/tetron-ladybird-play DESTINATION ${CMAKE_INSTALL_BINDIR})
