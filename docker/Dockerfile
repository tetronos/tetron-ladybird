# Build environment for Ladybird and the tetron-ladybird frontend.
#
# Why a container: Ladybird needs CMake >= 3.30 and clang-22, both newer than
# Ubuntu 24.04 ships. Installing them here keeps the host clean, and because the
# base is the same Ubuntu 24.04 (noble) as the developer machine, the binaries
# built here also run on the host.
FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive

# Package list from ladybird/Documentation/BuildInstructionsLadybird.md (Debian/Ubuntu
# section), plus wget/gnupg/lsb-release to add the Kitware and LLVM repositories.
RUN apt-get update && apt-get install -y --no-install-recommends \
        autoconf autoconf-archive automake build-essential ca-certificates ccache \
        curl fonts-liberation2 git glslang-tools gnupg libdrm-dev libgl1-mesa-dev \
        libncurses-dev libpipewire-0.3-dev libpulse-dev libtool libwayland-dev libxcb-icccm4-dev \
        lsb-release nasm ninja-build pkg-config python3-venv qt6-base-dev \
        qt6-positioning-dev qt6-tools-dev-tools qt6-wayland tar unzip wget zip \
    && rm -rf /var/lib/apt/lists/*

# Development files that vcpkg's Qt 6.10 build needs on Linux (LADYBIRD_BUILD_QT,
# see scripts/ladybird-build.sh): X11, xcb, xkbcommon, EGL, fontconfig.
RUN apt-get update && apt-get install -y --no-install-recommends \
        '^libxcb.*-dev' libegl1-mesa-dev libfontconfig1-dev libfreetype-dev \
        libglu1-mesa-dev libltdl-dev libx11-dev libx11-xcb-dev libxext-dev libxft-dev \
        libxi-dev libxkbcommon-dev libxkbcommon-x11-dev libxrender-dev bison flex gperf \
    && rm -rf /var/lib/apt/lists/*

# CMake >= 3.30 from Kitware, because noble has 3.28 and the Ladybird presets need 3.30.
RUN wget -qO- https://apt.kitware.com/keys/kitware-archive-latest.asc | gpg --dearmor > /usr/share/keyrings/kitware.gpg \
    && echo "deb [signed-by=/usr/share/keyrings/kitware.gpg] https://apt.kitware.com/ubuntu/ noble main" > /etc/apt/sources.list.d/kitware.list \
    && apt-get update && apt-get install -y --no-install-recommends cmake \
    && rm -rf /var/lib/apt/lists/*

# GNU Make 4.4, from source: noble has 4.3, which can not read the jobserver
# pipe Ladybird's dependency build passes down (libvpx fails to install).
RUN wget -qO /tmp/make.tar.gz https://ftp.gnu.org/gnu/make/make-4.4.1.tar.gz \
    && echo "dd16fb1d67bfab79a72f5e8390735c49e3e8e70b4945a15ab1f81ddb78658fb3  /tmp/make.tar.gz" | sha256sum -c - \
    && tar -xzf /tmp/make.tar.gz -C /tmp && cd /tmp/make-4.4.1 \
    && ./configure --prefix=/usr/local && make -j"$(nproc)" && make install \
    && rm -rf /tmp/make.tar.gz /tmp/make-4.4.1

# clang-22 and lld-22 from apt.llvm.org, the compiler Ladybird CI uses.
RUN wget -qO /usr/share/keyrings/llvm.asc https://apt.llvm.org/llvm-snapshot.gpg.key \
    && echo "deb [signed-by=/usr/share/keyrings/llvm.asc] https://apt.llvm.org/noble/ llvm-toolchain-noble-22 main" > /etc/apt/sources.list.d/llvm.list \
    && apt-get update && apt-get install -y --no-install-recommends clang-22 lld-22 llvm-22 \
    && rm -rf /var/lib/apt/lists/*

# Rust, installed system wide so the unprivileged build user can use it. Ladybird
# builds Rust crates (rust-toolchain.toml picks the exact version on first use),
# and the tetron-ladybird terminal layer is Rust too.
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path \
    && chmod -R a+rwX /opt/rustup /opt/cargo

ENV CC=clang-22 CXX=clang++-22
WORKDIR /src
