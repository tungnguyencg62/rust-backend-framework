# syntax=docker/dockerfile:1
# Image of the application: build with Rust, run on distroless (glibc, CA
# certificates, user "nonroot" uid 65532, no shell).
#
#   docker build -t shop-api .                         # from the project root
#   docker compose -f deploy/docker-compose.yml up -d --build
#
# The framework is fetched from GitHub at the tag in Cargo.toml: the build
# needs internet access. A release build needs 2 to 4 GB of RAM.

ARG RUST_IMAGE=rust:1.99-trixie
ARG RUNTIME_IMAGE=gcr.io/distroless/cc-debian13:nonroot

FROM ${RUST_IMAGE} AS build
WORKDIR /src
COPY . .
# The caches survive between builds: only changed crates are compiled again.
# Cargo.lock, when committed, pins every dependency (--locked).
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    locked=""; [ -f Cargo.lock ] && locked="--locked"; \
    CARGO_TARGET_DIR=/src/target cargo install $locked --path app --root /out \
    && mv /out/bin/* /server

FROM ${RUNTIME_IMAGE}
COPY --from=build /server /app/server
USER nonroot
EXPOSE 3000
ENV APP_ENV=production HOST=0.0.0.0 PORT=3000 LOG_FORMAT=json
HEALTHCHECK --interval=10s --timeout=5s --start-period=60s --retries=3 CMD ["/app/server", "healthcheck"]
ENTRYPOINT ["/app/server"]
CMD ["serve"]
