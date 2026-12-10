# syntax=docker/dockerfile:1.7
#
# 构建上下文必须是【仓库根目录】（同时包含 autofilm/ 与 mediawarp/）：
#   docker build -f autofilm/docker/Dockerfile -t autofilm:local .
# mediawarp/ 是 git submodule，构建前先 `git submodule update --init`；两个项目的源码
# 都从本地上下文取，构建过程不再 clone GitHub。

FROM rust:alpine AS builder

WORKDIR /workspace

RUN apk add --no-cache build-base musl-dev

COPY autofilm/Cargo.toml autofilm/Cargo.lock ./
COPY autofilm/alist-client-rs ./alist-client-rs
COPY autofilm/src ./src
COPY autofilm/build.rs ./build.rs
# build.rs 里的 vergen-gix 需要 git 元数据生成版本信息；只存在于 builder 阶段，
# 不会进入最终镜像。若从源码 zip（无 .git）构建，兜底开关保证 env!() 仍能编译。
COPY .git ./.git
ENV VERGEN_DEFAULT_ON_ERROR=1

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/workspace/target \
    cargo build --release --locked && \
    cp /workspace/target/release/autofilm /tmp/autofilm

# MediaWarp 使用 submodule mediawarp/（zian-yan/MediaWarp，当前指向 0757f0e，
# 即 v1.2.3 之后补上「日志按来源分目录 + 7 天保留」的提交）的源码编译。
# Go 依赖仍由 go mod download 从模块代理获取；如需完全离线，先在 mediawarp/
# 下执行 `go mod vendor`，并把下面的构建改成 `go build -mod=vendor`。
FROM --platform=$BUILDPLATFORM golang:1.26-alpine AS mediawarp-builder

ARG TARGETARCH=amd64
ENV GOTOOLCHAIN=auto \
    CGO_ENABLED=0

WORKDIR /src
COPY mediawarp/ .
RUN GOOS=linux GOARCH="${TARGETARCH}" go build -trimpath -ldflags "-s -w" \
        -o /tmp/mediawarp .

FROM alpine:latest

ENV TZ=Asia/Shanghai

RUN apk add --no-cache ca-certificates tzdata

COPY --from=builder /tmp/autofilm /usr/local/bin/autofilm
COPY --from=mediawarp-builder --chmod=755 /tmp/mediawarp /usr/local/bin/mediawarp

VOLUME ["/config", "/logs", "/media", "/fonts"]
WORKDIR /

ENTRYPOINT ["/usr/local/bin/autofilm"]

# 健康检查：面板启用时以 /healthz 为准；面板未启用（端口无人监听）按「进程存活」算健康，
# 否则所有不开面板的部署都会永久 unhealthy。端口与 web.listen 保持一致时才有意义。
# MediaWarp 的 phase 只作信息返回，代理起不来不会让容器被反复重启。
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
    CMD sh -c 'wget -qO- --timeout=3 http://127.0.0.1:8080/healthz >/dev/null 2>&1 && exit 0; \
               wget -qO- --timeout=3 http://127.0.0.1:8080/ >/dev/null 2>&1 && exit 1; \
               exit 0'
