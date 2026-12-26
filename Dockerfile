FROM --platform=$BUILDPLATFORM rust:1.100.1-trixie@sha256:a3425cc9e3be1e8aca3742fa9d3e149779c8c53f444da067f6747d5d0d6af882 AS deps
WORKDIR /tools
COPY <<EOT zig.sha256
3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a  zig-x86_64-linux-0.17.1.tar.xz
a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795  zig-aarch64-linux-0.17.1.tar.xz
EOT
RUN <<'EOT'
set -eu
zig="zig-$(uname -m)-linux-0.17.1"
verify() { sha256sum --check --ignore-missing zig.sha256; }
curl -fsSL https://ziglang.org/download/community-mirrors.txt | shuf > mirrors
while read -r mirror; do
  curl -fsSL --connect-timeout 5 --speed-limit 1000000 --speed-time 5 -o "$zig.tar.xz" "$mirror/$zig.tar.xz?source=forge" && verify && break
done < mirrors
verify || curl -fsSL -o "$zig.tar.xz" "https://ziglang.org/download/0.17.1/$zig.tar.xz"
verify
tar -xJf "$zig.tar.xz"
ln -s "/tools/$zig/zig" /usr/local/bin/zig
EOT
RUN cargo install --locked cargo-zigbuild@0.25.0
RUN rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY --parents apps/*/Cargo.toml packages/*/Cargo.toml ./
RUN <<'EOT'
set -eu
for app in apps/*; do
  mkdir "$app/src"
  echo 'fn main() {}' > "$app/src/main.rs"
done
for package in packages/*; do
  mkdir "$package/src"
  touch "$package/src/lib.rs"
done
cargo zigbuild --release --locked --workspace --bins \
  --target x86_64-unknown-linux-musl \
  --target aarch64-unknown-linux-musl
cargo clean --release --workspace \
  --target x86_64-unknown-linux-musl \
  --target aarch64-unknown-linux-musl
rm -r apps/*/src packages/*/src
EOT

FROM deps AS build
COPY . .
ARG FORGE_VERSION=dev
RUN cargo zigbuild --release --locked --workspace --bins \
      --target x86_64-unknown-linux-musl \
      --target aarch64-unknown-linux-musl \
 && mkdir -p /out/data \
 && mv target/x86_64-unknown-linux-musl/release /out/amd64 \
 && mv target/aarch64-unknown-linux-musl/release /out/arm64

FROM scratch AS feedd
ARG TARGETARCH
COPY --from=build /out/${TARGETARCH}/feedd /feedd
COPY LICENSE.txt apps/feedd/LICENSE-feed-rs packages/auth/LICENSE-SecLists /licenses/
COPY --from=build --chown=65532:65532 /out/data /data
USER 65532:65532
WORKDIR /data
ENV FEEDD_ADDR=0.0.0.0:8080 FEEDD_DATABASE=/data/feedd.sqlite3
EXPOSE 8080
ENTRYPOINT ["/feedd"]

FROM scratch AS hushd
ARG TARGETARCH
COPY --from=build /out/${TARGETARCH}/hushd /hushd
COPY LICENSE.txt packages/auth/LICENSE-SecLists /licenses/
COPY --from=build --chown=65532:65532 /out/data /data
USER 65532:65532
WORKDIR /data
ENV HUSHD_ADDR=0.0.0.0:8080 HUSHD_DNS_ADDR=0.0.0.0:53 HUSHD_DATABASE=/data/hushd.sqlite3
EXPOSE 8080 53/udp 53/tcp
ENTRYPOINT ["/hushd"]

FROM scratch AS pingd
ARG TARGETARCH
COPY --from=build /out/${TARGETARCH}/pingd /pingd
COPY LICENSE.txt packages/auth/LICENSE-SecLists /licenses/
COPY --from=build --chown=65532:65532 /out/data /data
USER 65532:65532
WORKDIR /data
ENV PINGD_ADDR=0.0.0.0:8080 PINGD_DATABASE=/data/pingd.sqlite3
EXPOSE 8080
ENTRYPOINT ["/pingd"]
