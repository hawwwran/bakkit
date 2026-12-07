# SPDX-License-Identifier: AGPL-3.0-or-later
# Another system to build the server ZIP on, for scripts/rebuild-in-container.
# Every input is pinned and was at least 14 days old when pinned
# (docs/adr/0002-toolchain-and-dependency-pinning.md): the image by digest,
# its packages through Debian's snapshot of the image's date, rustup by
# version and checksum. The toolchain, its components and targets, and
# wasm-bindgen are the build arguments the script reads from
# rust-toolchain.toml and Cargo.lock (`-` for none).
FROM debian:trixie-20261104-slim@sha256:a72b4433de1cf7d6bae0c4cee74d0547f58601a643b3375f070c51600d63b6b2

# Plain HTTP: the image has no CA certificates yet, and apt checks the
# archive's signatures with the keyring the image carries.
ARG SNAPSHOT=20261104T000000Z
RUN printf '%s\n' \
        'Types: deb' \
        "URIs: http://snapshot.debian.org/archive/debian/$SNAPSHOT" \
        'Suites: trixie trixie-updates' \
        'Components: main' \
        'Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg' \
        'Check-Valid-Until: no' \
        '' \
        'Types: deb' \
        "URIs: http://snapshot.debian.org/archive/debian-security/$SNAPSHOT" \
        'Suites: trixie-security' \
        'Components: main' \
        'Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg' \
        'Check-Valid-Until: no' \
        > /etc/apt/sources.list.d/debian.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates curl git gcc libc6-dev pkg-config libssl-dev nodejs npm python3 \
    && rm -rf /var/lib/apt/lists/*

ARG RUSTUP_VERSION=1.29.3
ARG RUSTUP_SHA256=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
ARG RUST_TOOLCHAIN
ARG RUST_COMPONENTS=-
ARG RUST_TARGETS=-
ARG WASM_BINDGEN
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:/usr/local/bin:/usr/bin:/bin
RUN test -n "$RUST_TOOLCHAIN" && test -n "$WASM_BINDGEN" \
    && curl --proto '=https' --tlsv1.2 -sSf -o /tmp/rustup-init \
        "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/x86_64-unknown-linux-gnu/rustup-init" \
    && echo "$RUSTUP_SHA256  /tmp/rustup-init" | sha256sum -c - \
    && chmod +x /tmp/rustup-init \
    && /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain "$RUST_TOOLCHAIN" \
    && rm /tmp/rustup-init \
    && if [ "$RUST_COMPONENTS" != - ]; then rustup component add $(echo "$RUST_COMPONENTS" | tr , ' '); fi \
    && if [ "$RUST_TARGETS" != - ]; then rustup target add $(echo "$RUST_TARGETS" | tr , ' '); fi \
    && cargo install -j 2 --locked --root /opt/tools wasm-bindgen-cli --version "$WASM_BINDGEN" \
    && rm -rf /opt/cargo/registry /opt/cargo/git \
    && chmod -R a+rX /opt/rustup /opt/cargo /opt/tools
