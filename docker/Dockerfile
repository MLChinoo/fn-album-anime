# syntax=docker/dockerfile:1
FROM node:22-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web .
RUN npm run check && npm run build

FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY keys keys
COPY --from=web /web/dist web/dist
# 发布仓库 owner/repo，留空则关闭在线更新
ARG UPDATE_REPO=
ENV UPDATE_REPO=$UPDATE_REPO
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    cargo build --release --locked -p server -p launcher -p bundle \
 && mkdir -p /out/bundle && cp target/release/server /out/bundle/ && cp target/release/launcher target/release/pack /out/
COPY models/libonnxruntime.so /out/bundle/
COPY models/*.onnx /out/models/
RUN chmod 755 /out/bundle/* && chmod 644 /out/models/* && /out/pack /out/bundle /out/models

# 发布时导出程序文件：docker build --target release -o out
FROM scratch AS release
COPY --from=build /out /

FROM debian:bookworm-slim
COPY --from=build /out/launcher /app/launcher
COPY --from=build /out/models /app/models
COPY --from=build /out/bundle /app/bundle
COPY THIRD_PARTY.md licenses /app/licenses/
ENV TZ=Asia/Shanghai
VOLUME /data
EXPOSE 8787
HEALTHCHECK --interval=60s --timeout=10s --start-period=90s CMD ["/app/launcher", "health"]
ENTRYPOINT ["/app/launcher"]
