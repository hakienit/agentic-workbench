FROM rust:1.99.0-slim-trixie@sha256:2752b332db73fdbb7dc576f06c82ed1f312005784ef913d7e04a28f5f55dc581 AS build
ENV RUSTUP_TOOLCHAIN=1.99.0
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p wb-server \
 && install -m 0755 target/release/wb-server /wb-server

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
RUN groupadd --system --gid 10001 wb \
 && useradd --system --uid 10001 --gid 10001 --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin wb
COPY --from=build /wb-server /usr/local/bin/wb-server
COPY deploy/wb-entrypoint.sh /usr/local/bin/wb-entrypoint
# No setuid or setgid file in the runtime image (SEC M-1): with no-new-privileges they are inert, this removes them.
RUN chmod 0755 /usr/local/bin/wb-entrypoint \
 && find / -xdev -type f -perm /6000 -exec chmod a-s {} +
USER 10001:10001
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/wb-entrypoint"]
CMD ["serve"]
