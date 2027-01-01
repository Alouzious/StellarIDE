# ── Stage 1: Build ───────────────────────────────────────────────────────────
FROM rust:1.100.1 AS builder

RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY src ./src
COPY migrations ./migrations

ENV SQLX_OFFLINE=true
RUN cargo build --release

# ── Stage 2: Runtime ─────────────────────────────────────────────────────────
FROM rust:1.100.1 AS runner

ENV RUSTUP_TOOLCHAIN=stable

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    wget \
    curl \
    docker.io \
    pkg-config \
    libssl-dev \
    libdbus-1-3 \
    libdbus-1-dev \
    && rm -rf /var/lib/apt/lists/*

# Download pre-built stellar CLI binary
RUN curl -L https://github.com/stellar/stellar-cli/releases/download/v23.4.0/stellar-cli-23.4.0-x86_64-unknown-linux-gnu.tar.gz \
    | tar -xz -C /usr/local/bin \
    && chmod +x /usr/local/bin/stellar \
    && ln -sf /usr/local/bin/stellar /usr/local/bin/soroban

# wasm32 target for compile/test
RUN rustup target add wasm32-unknown-unknown

# Scout's installer otherwise selects a dylint-link release that requires a newer Rust nightly.
RUN curl -fLsS https://static.crates.io/crates/cargo-scout-audit/cargo-scout-audit-0.3.16.crate \
    -o /tmp/cargo-scout-audit-0.3.16.crate \
    && echo "0239555bd6f4755d25b849b94613d1c126d84eb481f9b6223f21d54e8eb39a82  /tmp/cargo-scout-audit-0.3.16.crate" | sha256sum -c - \
    && mkdir -p /tmp/cargo-scout-audit \
    && tar -xzf /tmp/cargo-scout-audit-0.3.16.crate -C /tmp/cargo-scout-audit --strip-components=1 \
    && sed -i '/\.arg("dylint-link")/i\        .arg("--locked")\n        .arg("--version")\n        .arg("6.7.0")' /tmp/cargo-scout-audit/build.rs \
    && cargo install --locked --path /tmp/cargo-scout-audit \
    && rm -rf /tmp/cargo-scout-audit /tmp/cargo-scout-audit-0.3.16.crate

# Pre-compile Scout detectors so first audit run is fast
RUN mkdir -p /tmp/scout-warmup/src && \
    echo '#![no_std]\nuse soroban_sdk::{contract, contractimpl};\n#[contract]\npub struct W;\n#[contractimpl]\nimpl W {}' \
    > /tmp/scout-warmup/src/lib.rs && \
    echo '[package]\nname="warmup"\nversion="0.1.0"\nedition="2021"\n[lib]\ncrate-type=["cdylib"]\n[dependencies]\nsoroban-sdk={version="22"}' \
    > /tmp/scout-warmup/Cargo.toml && \
    cd /tmp/scout-warmup && \
    cargo scout-audit --output-format json || true

WORKDIR /app
COPY --from=builder /app/target/release/backend ./backend
COPY --from=builder /app/migrations ./migrations

EXPOSE 8080
CMD ["./backend"]
