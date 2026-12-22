FROM rust:1.99.0-slim-trixie@sha256:2752b332db73fdbb7dc576f06c82ed1f312005784ef913d7e04a28f5f55dc581 AS build
ENV RUSTUP_TOOLCHAIN=1.99.0
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p wb-server \
 && install -m 0755 target/release/wb-server /wb-server

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS web
# Web build (ADR-0025). Node comes from the official tarball, checked against the SHA-256 of
# scripts/ci-linux-setup.sh before anything is extracted. libatomic1 is added as a precaution (the node
# binary names libatomic.so.1; unproven on the slim base, confirm in the Colima record). Network commands
# (apt-get, curl, npm ci) come before the build only.
WORKDIR /src
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl xz-utils libatomic1 \
 && rm -rf /var/lib/apt/lists/*
COPY .nvmrc package.json package-lock.json .npmrc ./
COPY apps/web/package.json apps/web/
COPY packages/ui/package.json packages/ui/
RUN set -eu; \
    node_version=$(tr -d '[:space:]' <.nvmrc); \
    case "$(uname -m)" in x86_64) node_arch=x64 ;; aarch64) node_arch=arm64 ;; *) echo "unsupported CPU $(uname -m) for the Node download" >&2; exit 1 ;; esac; \
    case "$node_version-$node_arch" in \
      26.15.0-x64) node_sha256=8cca2e7a67e8e7d21ba7929638b18c5ad1c77a3229c1105b687dd1522b7c3fc6 ;; \
      26.15.0-arm64) node_sha256=9e5b85bcf94d014fa1790a3215f9d72974ad5832fa9f9b9459fa01d415fd30af ;; \
      *) echo "no pinned SHA-256 for Node $node_version ($node_arch) of .nvmrc; add it here and in scripts/ci-linux-setup.sh" >&2; exit 1 ;; \
    esac; \
    node_tar="node-v$node_version-linux-$node_arch.tar.xz"; \
    curl -fsSL --proto '=https' --proto-redir '=https' -o "$node_tar" "https://nodejs.org/dist/v$node_version/$node_tar"; \
    printf '%s  %s\n' "$node_sha256" "$node_tar" | sha256sum -c -; \
    tar -xJf "$node_tar" --strip-components=1 -C /usr/local; \
    rm "$node_tar"; \
    [ "$(node --version)" = "v$node_version" ] || { echo "node --version is not v$node_version" >&2; exit 1; }
RUN npm_config_cache=/tmp/npm-cache npm ci --ignore-scripts --no-audit --no-fund && rm -rf /tmp/npm-cache
COPY tsconfig.base.json ./
COPY apps/web/ apps/web/
COPY packages/ui/ packages/ui/
# The modes of the copied sources would otherwise reach the image through the build: set them (0755, 0644).
RUN npm_config_offline=true npm_config_update_notifier=false npm run build \
 && find apps/web/dist -type d -exec chmod 0755 {} + \
 && find apps/web/dist -type f -exec chmod 0644 {} + \
 && (cd apps/web/dist && find . -type f -print0 | sort -z | xargs -0 sha256sum) >/src/web-dist.sha256

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
RUN groupadd --system --gid 10001 wb \
 && useradd --system --uid 10001 --gid 10001 --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin wb
COPY --from=build /wb-server /usr/local/bin/wb-server
COPY --from=web /src/apps/web/dist /srv/web
COPY --from=web /src/web-dist.sha256 /usr/local/share/wb/web-dist.sha256
COPY deploy/wb-entrypoint.sh /usr/local/bin/wb-entrypoint
# No setuid or setgid file in the runtime image (SEC M-1): with no-new-privileges they are inert, this removes them.
RUN chmod 0755 /usr/local/bin/wb-entrypoint \
 && find / -xdev -type f -perm /6000 -exec chmod a-s {} +
USER 10001:10001
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/wb-entrypoint"]
CMD ["serve"]
