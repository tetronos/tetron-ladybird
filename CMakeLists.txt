# tetron-ladybird: C++ engine adapter (frontend/) linked with the Rust terminal
# UI (ui/) against an installed Ladybird (scripts/ladybird-build.sh installs it
# to build/ladybird-prefix). Build: scripts/build.sh
cmake_minimum_required(VERSION 3.25)
project(tetron-ladybird LANGUAGES C CXX)

# Same language level and the ABI-relevant flags Ladybird builds with
# (ladybird/Meta/CMake/compile_options.cmake).
set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
add_compile_options(-fno-exceptions -fsigned-char -march=x86-64-v2 -Wall -Wextra)

find_package(Lagom REQUIRED)

# The Rust UI as a static library, built by cargo into ui/target.
set(TETRON_UI_LIB "${CMAKE_SOURCE_DIR}/ui/target/release/libtetron_term.a")
file(GLOB_RECURSE TETRON_UI_SOURCES CONFIGURE_DEPENDS "${CMAKE_SOURCE_DIR}/ui/src/*.rs")
add_custom_command(
    OUTPUT "${TETRON_UI_LIB}"
    COMMAND cargo build --release --manifest-path "${CMAKE_SOURCE_DIR}/ui/Cargo.toml"
    DEPENDS ${TETRON_UI_SOURCES} "${CMAKE_SOURCE_DIR}/ui/Cargo.toml"
    COMMENT "cargo build (ui)"
    VERBATIM
)
add_custom_target(tetron_ui_build DEPENDS "${TETRON_UI_LIB}")
add_library(tetron_ui STATIC IMPORTED)
set_target_properties(tetron_ui PROPERTIES IMPORTED_LOCATION "${TETRON_UI_LIB}")
add_dependencies(tetron_ui tetron_ui_build)

add_executable(tetron-ladybird
    frontend/main.cpp
    frontend/TetronView.cpp
)
target_include_directories(tetron-ladybird PRIVATE frontend)
target_link_libraries(tetron-ladybird PRIVATE
    Lagom::AK Lagom::LibCore Lagom::LibGfx Lagom::LibMain Lagom::LibURL
    Lagom::LibWeb Lagom::LibWebCommon Lagom::LibWebView
    tetron_ui pthread dl m
)

# Installed next to Ladybird's own layout: bin/ beside libexec/ (helper
# processes) and share/Lagom (resources), which Ladybird finds from the
# executable's location.
include(GNUInstallDirs)
install(TARGETS tetron-ladybird RUNTIME DESTINATION ${CMAKE_INSTALL_BINDIR})
