FROM rust:1.100-alpine AS builder
RUN apk add --no-cache musl-dev gcc
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
# Build the dependency graph against a stub so a source-only change reuses it.
RUN mkdir -p src && echo 'fn main() {}' > src/main.rs \
 && cargo build --release --locked \
 && rm -rf src
COPY src ./src
COPY assets ./assets
# COPY preserves the checkout's mtimes, which can predate the stub build above and make cargo
# treat the crate as fresh, shipping the stub. Touch to force the rebuild, then assert that a real
# binary came out.
RUN find src -name '*.rs' -exec touch {} + \
 && cargo build --release --locked \
 && test -s target/release/filemanager

FROM alpine:3.22
RUN apk add --no-cache su-exec 7zip unzip libarchive-tools \
 && mkdir -p /data /var/lib/filemanager \
 && chown 65532:65532 /data /var/lib/filemanager \
 && ln -s /var/lib/filemanager/state.sqlite /state.sqlite
COPY --from=builder /app/target/release/filemanager /usr/local/bin/filemanager
COPY .deploy/entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod 755 /usr/local/bin/filemanager /usr/local/bin/entrypoint.sh
VOLUME /data /var/lib/filemanager
EXPOSE 3001
ENV PUID=65532 \
    PGID=65532
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
CMD ["--data", "/data", "--listen", "0.0.0.0:3001"]
