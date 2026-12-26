# Ubuntu 22.04 (glibc 2.35), the oldest system a download runs on.
# `build`: what compiling and bundling the launcher needs; the Rust and Node toolchains are mounted
# from the host. `run`: a plain desktop without WebKitGTK, to start the AppImage as a player would.
FROM ubuntu:22.04 AS base
ENV DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates file binutils

FROM base AS build
RUN apt-get install -y --no-install-recommends build-essential cmake ninja-build pkg-config curl patchelf \
    squashfs-tools xdg-utils python3 libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libssl-dev \
    libx11-dev libxext-dev libwayland-dev libxkbcommon-dev libasound2-dev libpulse-dev libudev-dev
# The AppImage carries every gdk-pixbuf loader of this system. The TIFF one pulls libtiff and through it
# libjbig, which is GPL; the launcher reads no TIFF. release.yml does the same on its runner.
RUN rm /usr/lib/x86_64-linux-gnu/gdk-pixbuf-2.0/2.10.0/loaders/libpixbufloader-tiff.so \
    && /usr/lib/x86_64-linux-gnu/gdk-pixbuf-2.0/gdk-pixbuf-query-loaders --update-cache

# The libraries an AppImage leaves to the system, a software Vulkan driver, and a hidden screen.
FROM base AS run
RUN apt-get install -y --no-install-recommends xvfb xauth xdotool imagemagick mesa-vulkan-drivers libvulkan1 \
    libgl1 libegl1 libgles2 libfontconfig1 libfreetype6 libharfbuzz0b libfribidi0 libx11-6 libxcb1 libasound2 \
    fonts-dejavu-core util-linux
