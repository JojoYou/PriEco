# syntax=docker/dockerfile:1
FROM rust:1.96-bookworm AS builder

# Dependencies
RUN apt-get update && apt-get install -y --no-install-recommends \
    clang llvm libclang-dev cmake \
    libssl-dev libzstd-dev \
    libsnappy-dev liblz4-dev \
    python3 git \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build

ARG FEATURES=cuda

COPY . .

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/build/target \
    cargo build --release -p prieco_rs --features ${FEATURES} \
    && mkdir -p /out \
    && cp target/release/prieco_rs /out/ \
    && cp target/release/libonnxruntime*.so* /out/

# Runtime
FROM nvidia/cuda:11.8.0-cudnn8-runtime-ubuntu22.04 AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates libssl3 libzstd1 libstdc++6 \
    && rm -rf /var/lib/apt/lists/*

RUN useradd -m -u 1001 prieco

WORKDIR /app

COPY --from=builder /out/libonnxruntime*.so* /usr/local/lib/
RUN ldconfig

ENV ORT_STRATEGY=system
ENV ORT_DYLIB_PATH=/usr/local/lib/libonnxruntime.so

COPY --chown=prieco:prieco --from=builder /out/prieco_rs ./prieco_rs
COPY --chown=prieco:prieco backend/data/ ./backend/data/
COPY --chown=prieco:prieco frontend/ ./frontend/
COPY --chown=prieco:prieco container/entrypoint.sh ./entrypoint.sh

RUN chmod +x entrypoint.sh \
    && mkdir -p data/tantivy data/blobs data/meta data/vectors runtime/config frontend/site \
    && chown -R prieco:prieco data runtime frontend/site \
    && chown prieco:prieco /app

VOLUME ["/app/data/tantivy", "/app/data/blobs", "/app/data/meta", "/app/data/vectors", "/app/runtime"]

USER prieco
ENTRYPOINT ["/app/entrypoint.sh"]
