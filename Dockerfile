# Base images come from AWS's mirror of the Docker official images rather than
# Docker Hub, whose limits on shared CI IPs have failed deploys. No `# syntax=` line,
# for the same reason: the built-in Dockerfile frontend is enough.

# ---------- Stage 1: build the frontend bundle ----------
FROM public.ecr.aws/docker/library/node:20-alpine AS frontend
WORKDIR /app
COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci
COPY frontend ./
RUN npm run build
# /app/dist now contains index.html + assets/

# ---------- Stage 2: build the Rust binary in release mode ----------
FROM public.ecr.aws/docker/library/rust:1-bookworm AS backend
ARG CACHE_VERSION
WORKDIR /src
# Cache deps separately from source for faster rebuilds.
COPY backend/Cargo.toml backend/Cargo.lock ./backend/
RUN mkdir -p backend/src && echo "fn main() {}" > backend/src/main.rs \
    && cd backend && cargo build --release --quiet \
    && cargo clean --release -p backend \
    && rm -rf src
COPY backend ./backend
# `cargo clean -p` drops the placeholder binary wherever this Cargo version keeps it,
# and `touch` makes the real sources newer than any leftover fingerprint. Without
# both, Cargo can reuse the placeholder `fn main() {}` and ship a binary that exits at once.
RUN cd backend && touch src/main.rs \
    && CACHE_VERSION=${CACHE_VERSION} cargo build --release --quiet \
    && size=$(stat -c %s target/release/backend) \
    && if [ "$size" -lt 5000000 ]; then \
         echo "backend binary is only $size bytes: placeholder build was reused" >&2; exit 1; \
       fi

# ---------- Stage 3: country database for analytics ----------
# DB-IP's free IP-to-Country Lite database (CC BY 4.0, https://db-ip.com), refreshed on every
# build. A new month's file can appear a few days late, so fall back to last month's. If both
# downloads fail, the build continues and analytics records the country as "unknown".
FROM public.ecr.aws/docker/library/debian:bookworm-slim AS geo
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
RUN mkdir -p /geo && cd /geo \
    && for month in "$(date -u +%Y-%m)" "$(date -u -d "$(date -u +%Y-%m-01) -1 day" +%Y-%m)"; do \
         if curl -fsSL "https://download.db-ip.com/free/dbip-country-lite-${month}.mmdb.gz" -o country.mmdb.gz; then \
           gunzip -f country.mmdb.gz && echo "using dbip-country-lite-${month}" && break; \
         fi; \
       done; \
    [ -s country.mmdb ] || echo "WARNING: no country database downloaded; countries will be unknown" >&2

# ---------- Stage 4: minimal runtime image ----------
FROM public.ecr.aws/docker/library/debian:bookworm-slim
WORKDIR /app
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=backend  /src/backend/target/release/backend  /app/backend
COPY --from=backend  /src/backend/data                    /app/data
COPY --from=backend  /src/backend/templates               /app/templates
COPY --from=frontend /app/dist                            /app/public
COPY --from=geo      /geo/                                /app/geo/
# Rocket reads address/port from these env vars; ACA defaults to 8080.
ENV ROCKET_ADDRESS=0.0.0.0 \
    ROCKET_PORT=8080 \
    PUBLIC_DIR=/app/public
EXPOSE 8080
CMD ["/app/backend"]
