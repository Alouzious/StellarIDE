# ── Stage 1: Build ───────────────────────────────────────────────────────────
FROM node:22-alpine AS builder

WORKDIR /app

ARG VITE_API_URL=http://localhost:8080
ARG VITE_APP_NAME=StellarIDE
ARG VITE_STELLAR_NETWORK=TESTNET
ARG VITE_WALLET_PROVIDER=freighter
ARG VITE_MAINNET_RPC_URL=https://mainnet.sorobanrpc.com
ENV VITE_API_URL=$VITE_API_URL \
    VITE_APP_NAME=$VITE_APP_NAME \
    VITE_STELLAR_NETWORK=$VITE_STELLAR_NETWORK \
    VITE_WALLET_PROVIDER=$VITE_WALLET_PROVIDER \
    VITE_MAINNET_RPC_URL=$VITE_MAINNET_RPC_URL

COPY package.json package-lock.json ./
RUN apk add --no-cache python3 make g++ linux-headers libusb-dev eudev-dev
RUN npm ci

COPY . .
RUN npm run build

# ── Stage 2: Serve ───────────────────────────────────────────────────────────
FROM nginx:alpine AS runner

# Remove default nginx config
RUN rm /etc/nginx/conf.d/default.conf

# Copy custom nginx config
COPY nginx.conf /etc/nginx/conf.d/default.conf

# Copy built assets
COPY --from=builder /app/dist /usr/share/nginx/html

EXPOSE 80

CMD ["nginx", "-g", "daemon off;"]
