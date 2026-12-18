# syntax=docker/dockerfile:1
FROM --platform=$BUILDPLATFORM rust:1.99-trixie@sha256:8a4e90c7946b74626488b1446f712c0fe0ed1a596cbd3d871684bc9c5433ae07 AS build
ARG TARGETARCH
ARG WOT_SERVER_VERSION
ARG WOT_GAME_VERSION
WORKDIR /build
RUN test "$TARGETARCH" = arm64 && rustup target add aarch64-unknown-linux-gnu
RUN if [ "$(dpkg --print-architecture)" != arm64 ]; then \
      apt-get update && apt-get install -y --no-install-recommends gcc-aarch64-linux-gnu libc6-dev-arm64-cross && \
      rm -rf /var/lib/apt/lists/*; \
    fi
COPY Cargo.toml Cargo.lock ./
COPY tools/ tools/
COPY bots/ bots/
COPY src/ src/
COPY tests/*.rs tests/
ENV WOT_SERVER_VERSION=$WOT_SERVER_VERSION WOT_GAME_VERSION=$WOT_GAME_VERSION
RUN --mount=type=cache,id=wot-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=wot-bot-release-target,target=/build/target,sharing=locked \
    if [ "$(dpkg --print-architecture)" != arm64 ]; then \
      export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc; \
    fi && \
    cargo build --jobs 2 --locked --release --package bot-skill4ltu --target aarch64-unknown-linux-gnu --bin bot-skill4ltu && \
    cp target/aarch64-unknown-linux-gnu/release/bot-skill4ltu /bot-skill4ltu

FROM debian:trixie-slim@sha256:a72b4433de1cf7d6bae0c4cee74d0547f58601a643b3375f070c51600d63b6b2
WORKDIR /opt/bot-skill4ltu
COPY LICENSE THIRD_PARTY_NOTICES.md /usr/share/licenses/bot-skill4ltu/
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build /bot-skill4ltu ./bot-skill4ltu
COPY bots/bot-skill4ltu/model/skill4ltu.onnx ./skill4ltu.onnx
USER 10001:10001
ENTRYPOINT ["/opt/bot-skill4ltu/bot-skill4ltu"]
CMD ["--model=/opt/bot-skill4ltu/skill4ltu.onnx"]
