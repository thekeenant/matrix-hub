# Everything needed to build and deploy Matrix Hub, pinned, so any machine
# with Docker gets the same build: the Xtensa Rust toolchain, ESP-IDF's
# build dependencies, espflash, Node (web UI) and protoc.
#
# Use it through compose.yml: `docker compose run --rm xtask` builds and
# deploys over WiFi. The repo is mounted in, not copied, and the secrets in
# .env are read at build time from the mount, never stored in the image.
FROM rust:1.100-bookworm

ARG ESPUP_VERSION=0.19.0
ARG ESP_TOOLCHAIN_VERSION=1.100.0.0
ARG LDPROXY_VERSION=0.3.5
ARG ESPFLASH_VERSION=4.7.0
ARG NODE_VERSION=22.24.0
ARG PROTOC_VERSION=29.3

# ESP-IDF's build dependencies (it installs its own compilers into .embuild)
RUN apt-get update && apt-get install -y --no-install-recommends \
        bison ccache cmake dfu-util flex git gperf libffi-dev libssl-dev \
        libudev-dev libusb-1.0-0 ninja-build pkg-config python3 python3-pip \
        python3-venv unzip wget xz-utils \
    && rm -rf /var/lib/apt/lists/*

RUN arch="$(dpkg --print-architecture | sed 's/amd64/x64/')" \
    && curl -fsSL "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-${arch}.tar.xz" \
        | tar -xJ -C /usr/local --strip-components=1 \
    && arch="$(uname -m | sed 's/aarch64/aarch_64/')" \
    && curl -fsSL -o /tmp/protoc.zip \
        "https://github.com/protocolbuffers/protobuf/releases/download/v${PROTOC_VERSION}/protoc-${PROTOC_VERSION}-linux-${arch}.zip" \
    && unzip -q -o /tmp/protoc.zip -d /usr/local bin/protoc 'include/*' \
    && rm /tmp/protoc.zip

# Build as an ordinary user (uid 1000) so files written into the mounted
# repo aren't owned by root. The cache volumes in compose.yml start out
# with these directories' owner.
RUN useradd --create-home --uid 1000 builder \
    && mkdir -p /work/target /work/.embuild /work/frontend/node_modules \
        /work/xtask/target /usr/local/cargo/registry \
    && chown -R builder /work /usr/local/cargo /usr/local/rustup
USER builder

RUN cargo install --locked \
        "espup@${ESPUP_VERSION}" "ldproxy@${LDPROXY_VERSION}" \
        "espflash@${ESPFLASH_VERSION}" \
    && espup install --targets esp32s3 \
        --toolchain-version "${ESP_TOOLCHAIN_VERSION}" \
        --export-file /home/builder/export-esp.sh \
    && rm -rf /usr/local/cargo/registry/* \
    && git config --global --add safe.directory /work

WORKDIR /work
ENTRYPOINT ["bash", "-c", ". /home/builder/export-esp.sh && exec cargo xtask \"$@\"", "xtask"]
CMD ["deploy"]
