# xhsctl 容器镜像（多阶段构建）
FROM rust:1-bookworm AS builder
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
RUN cargo build --release -p xhsctl

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=builder /src/target/release/xhsctl /usr/local/bin/xhsctl
# 会话与指标库默认在 ~/.xhsctl；容器内把 HOME 设为 /data 并挂卷
ENV HOME=/data
VOLUME /data
ENTRYPOINT ["xhsctl"]
