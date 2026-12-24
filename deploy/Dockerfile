# syntax=docker/dockerfile:1

# The sha256s in the claude stages are from
# https://downloads.claude.ai/claude-code-releases/<version>/manifest.json
# (platforms.linux-x64 and linux-arm64, .checksum).
ARG CLAUDE_CODE_VERSION=2.1.352

FROM scratch AS claude-amd64
ARG CLAUDE_CODE_VERSION
ADD --chmod=755 --checksum=sha256:8bc94a846d365351c589c3e249b3c15de0f4fa7b17e32b903ad137d9cfdfa2fa \
    https://downloads.claude.ai/claude-code-releases/${CLAUDE_CODE_VERSION}/linux-x64/claude /claude

FROM scratch AS claude-arm64
ARG CLAUDE_CODE_VERSION
ADD --chmod=755 --checksum=sha256:c8cb45c2b0d99c8ff8c8d5c82bee3164a367da500de74635afb656278edf8588 \
    https://downloads.claude.ai/claude-code-releases/${CLAUDE_CODE_VERSION}/linux-arm64/claude /claude

FROM claude-${TARGETARCH} AS claude

FROM runtime AS playwright
USER root
RUN apt-get update \
    && apt-get install -y --no-install-recommends nodejs npm \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /opt/playwright
COPY deploy/playwright/package.json deploy/playwright/package-lock.json ./
RUN npm ci --no-audit --no-fund \
    && test ! -e node_modules/@playwright/cli/node_modules \
    && node -e ' \
        const want = require("@playwright/cli/package.json").dependencies.playwright; \
        const got = require("playwright/package.json").version; \
        if (got !== want) throw new Error(`playwright ${got}, @playwright/cli wants ${want}`);'

FROM debian:trixie-slim AS check-tools
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
RUN --mount=type=bind,source=scripts/install,target=/src/scripts/install \
    PREFIX=/opt/check-tools /src/scripts/install

FROM runtime
USER root
RUN apt-get update \
    && apt-get install -y --no-install-recommends gcc libc6-dev curl procps nodejs \
    && rm -rf /var/lib/apt/lists/*
COPY --link --from=playwright /opt/playwright /opt/playwright
ENV PLAYWRIGHT_BROWSERS_PATH=/opt/ms-playwright \
    NODE_PATH=/opt/playwright/node_modules
RUN ln -s "$NODE_PATH/playwright/cli.js" /usr/local/bin/playwright \
    && playwright install --with-deps chromium \
    && apt-get install -y --no-install-recommends fonts-dejavu-core \
    && rm -rf /var/lib/apt/lists/*
COPY --chmod=755 deploy/playwright-cli /usr/local/bin/playwright-cli
ARG SCCACHE_VERSION=0.18.0 TARGETARCH
RUN <<EOF
set -eu
case "$TARGETARCH" in
amd64) target=x86_64 sha=45f1447fbe231e3037bde351ef70677dd212216c8d62ae7ca409fecc4d6acc89 ;;
arm64) target=aarch64 sha=2b3284d5da3b46a47dc4229e75bb7b88ac4aa99c8d754fb7d2f84997e5a4354a ;;
*) echo "sccache: no release for $TARGETARCH" >&2; exit 1 ;;
esac
name="sccache-v$SCCACHE_VERSION-$target-unknown-linux-musl"
# curl's --retry alone retries only some HTTP errors:
# https://curl.se/docs/manpage.html#--retry-all-errors
curl --proto '=https' --tlsv1.2 -sSfL --retry 5 --retry-all-errors \
  -o /tmp/sccache.tar.gz \
  "https://github.com/mozilla/sccache/releases/download/v$SCCACHE_VERSION/$name.tar.gz"
echo "$sha  /tmp/sccache.tar.gz" | sha256sum -c -
mkdir -p /usr/local/libexec
tar -xzf /tmp/sccache.tar.gz -C /usr/local/libexec --strip-components=1 "$name/sccache"
rm /tmp/sccache.tar.gz
EOF
COPY --chmod=755 deploy/sccache /usr/local/bin/sccache
COPY --chmod=755 deploy/entrypoint /usr/local/bin/entrypoint
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:/opt/check-tools/bin:$PATH \
    RUSTC_WRAPPER=sccache SCCACHE_DIR=/var/cache/sccache \
    SCCACHE_IDLE_TIMEOUT=0 SCCACHE_CACHE_SIZE=50G
ENV LINEWRIGHT_SESSION_PASS_ENV=RUSTUP_HOME,CARGO_HOME,CARGO_BUILD_JOBS,RUSTC_WRAPPER,SCCACHE_DIR,PLAYWRIGHT_BROWSERS_PATH,NODE_PATH
RUN install -d -o linewright -g "$(id -g linewright)" \
    "$RUSTUP_HOME" "$CARGO_HOME" "$CARGO_HOME/registry" "$SCCACHE_DIR" /data
USER linewright
RUN install -d -m 700 /home/linewright/.claude
COPY rust-toolchain.toml /tmp/toolchain/
ARG RUSTUP_VERSION=1.29.1
RUN curl --proto '=https' --tlsv1.2 -sSf -o /tmp/rustup-init.sh https://sh.rustup.rs \
    && RUSTUP_VERSION=$RUSTUP_VERSION sh /tmp/rustup-init.sh -y --no-modify-path \
        --profile minimal --default-toolchain none \
    && rm /tmp/rustup-init.sh \
    && cd /tmp/toolchain && rustup toolchain install
COPY --link --from=check-tools /opt/check-tools /opt/check-tools
COPY linewright.yaml ./
COPY --link --from=claude /claude /usr/local/bin/claude
ARG CLAUDE_CODE_VERSION
RUN claude --version | grep -qF "${CLAUDE_CODE_VERSION} "
COPY --link --from=base /usr/local/bin/lw /usr/local/bin/lw
ENTRYPOINT ["tini", "--", "/usr/local/bin/entrypoint"]
CMD ["serve"]
