FROM rust:latest

ENV PATH="/usr/local/cargo/bin:${PATH}"

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    pkg-config \
    libssl-dev \
    libdbus-1-3 \
    curl \
    git \
    nano \
    vim \
    less \
    grep \
    findutils \
    procps \
    && rm -rf /var/lib/apt/lists/*

# wasm32 target
RUN rustup target add wasm32v1-none

# Download pre-built stellar CLI binary instead of compiling from source
RUN curl -L https://github.com/stellar/stellar-cli/releases/download/v30.1.0/stellar-cli-30.1.0-x86_64-unknown-linux-gnu.tar.gz \
    | tar -xz -C /usr/local/bin \
    && chmod +x /usr/local/bin/stellar \
    && ln -sf /usr/local/bin/stellar /usr/local/bin/soroban

# Scout static analyzer for contract auditing
RUN cargo install cargo-scout-audit --version 0.3.16 --locked

WORKDIR /workspace
