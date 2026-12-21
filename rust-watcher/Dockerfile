FROM rust:1-bookworm AS dependencies
WORKDIR /src
COPY rust-watcher/Cargo.toml rust-watcher/Cargo.lock ./
# Cache dependencies independently of the provider implementations.
RUN mkdir src && echo 'fn main() {}' > src/main.rs \
    && cargo build --release --locked \
    && cargo clean --release -p steam-watcher-rust && rm src/main.rs

FROM dependencies AS build
COPY rust-watcher/src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl libc6-i386 lib32gcc-s1 lib32stdc++6 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home steam \
    && mkdir -p /opt/steamcmd /data \
    && curl -fsSL --retry 3 https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz -o /tmp/steamcmd.tar.gz \
    && tar -xzf /tmp/steamcmd.tar.gz -C /opt/steamcmd \
    && rm /tmp/steamcmd.tar.gz \
    && chown -R steam:steam /opt/steamcmd /data
COPY --from=build /src/target/release/steam-watcher-rust /usr/local/bin/steam-watcher-rust
USER steam
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --retries=3 \
    CMD ["/usr/local/bin/steam-watcher-rust", "--check-health"]
ENTRYPOINT ["/usr/local/bin/steam-watcher-rust"]
