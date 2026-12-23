# Builds the Sync Server from the root of the repository:
# docker build --file crates/cryterm-sync-server/Dockerfile --tag cryterm-sync-server .

# rustup installs the toolchain pinned in rust-toolchain.toml if it differs.
FROM rust:1.100.1-slim-trixie AS build
WORKDIR /cryterm
COPY . .
RUN cargo build --release --locked --package cryterm-sync-server

FROM debian:trixie-slim
# To check the certificate of the sign-in service
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/
COPY --from=build /cryterm/target/release/cryterm-sync-server /usr/local/bin/
USER 10001:10001
ENV CRYTERM_LISTEN_ADDR=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["cryterm-sync-server"]
