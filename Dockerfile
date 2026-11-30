# syntax=docker/dockerfile:1

ARG DEBIAN_RELEASE=trixie
# The sha256s in the tools stages are gh's from
# https://github.com/cli/cli/releases/download/v<version>/gh_<version>_checksums.txt
# and Claude Code's from
# https://downloads.claude.ai/claude-code-releases/<version>/manifest.json
# (platforms.linux-x64 and linux-arm64, .checksum).
ARG CLAUDE_CODE_VERSION=2.1.326 GH_VERSION=2.106.0

FROM rust:1-slim-${DEBIAN_RELEASE} AS build
WORKDIR /src
COPY rust-toolchain.toml ./
RUN rustup toolchain install
ARG LINEWRIGHT_COMMIT
RUN --mount=type=bind,source=Cargo.toml,target=Cargo.toml \
    --mount=type=bind,source=Cargo.lock,target=Cargo.lock \
    --mount=type=bind,source=crates,target=crates \
    --mount=type=bind,source=briefs,target=briefs \
    --mount=type=bind,source=docs/specs/assets,target=docs/specs/assets \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --release --locked \
    && cp target/release/lw /usr/local/bin/lw

FROM scratch AS tools-amd64
ARG GH_VERSION CLAUDE_CODE_VERSION
ADD --checksum=sha256:d76d387b8fe7619b9b7bfdf40883fa2b38f6e80cf773a3f4b1fcd5e8070ab346 \
    https://github.com/cli/cli/releases/download/v${GH_VERSION}/gh_${GH_VERSION}_linux_amd64.deb /gh.deb
ADD --chmod=755 --checksum=sha256:b6b3647d981130dc44fc670846ae97b6cde531ffb667cf9c4d17cfcafb38cb37 \
    https://downloads.claude.ai/claude-code-releases/${CLAUDE_CODE_VERSION}/linux-x64/claude /claude

FROM scratch AS tools-arm64
ARG GH_VERSION CLAUDE_CODE_VERSION
ADD --checksum=sha256:8951c515bd53f48b5b98803441d88673651beac96cebbc07a04c3311867148e5 \
    https://github.com/cli/cli/releases/download/v${GH_VERSION}/gh_${GH_VERSION}_linux_arm64.deb /gh.deb
ADD --chmod=755 --checksum=sha256:98d56f6ffe53469767a74864a38eaf359d62ef557a8de1b1ad524d61a66ec119 \
    https://downloads.claude.ai/claude-code-releases/${CLAUDE_CODE_VERSION}/linux-arm64/claude /claude

FROM tools-${TARGETARCH} AS tools

FROM debian:${DEBIAN_RELEASE}-slim AS runtime
RUN --mount=type=bind,from=tools,source=/gh.deb,target=/tmp/gh.deb \
    apt-get update \
    && apt-get install -y --no-install-recommends \
        bash ca-certificates git jq python3 ripgrep tini /tmp/gh.deb \
    && rm -rf /var/lib/apt/lists/*
COPY --link --from=tools /claude /usr/local/bin/claude
ARG GH_VERSION CLAUDE_CODE_VERSION
RUN gh --version | grep -qF "gh version ${GH_VERSION} " \
    && claude --version | grep -qF "${CLAUDE_CODE_VERSION} "
ARG LINEWRIGHT_UID=1000 LINEWRIGHT_GID=1000
RUN (getent group "$LINEWRIGHT_GID" >/dev/null || groupadd --gid "$LINEWRIGHT_GID" linewright) \
    && useradd --uid "$LINEWRIGHT_UID" --gid "$LINEWRIGHT_GID" \
        --create-home --shell /bin/bash linewright
USER linewright
WORKDIR /home/linewright
ENTRYPOINT ["tini", "--", "lw"]
CMD ["serve"]

FROM runtime AS base
COPY --link --from=build /usr/local/bin/lw /usr/local/bin/lw
LABEL org.opencontainers.image.source="https://github.com/tibbe/linewright" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.description="Linewright, Claude Code, git, gh, and python3"
