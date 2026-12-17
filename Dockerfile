FROM rust:1-slim-bookworm AS builder
WORKDIR /src
COPY . .
RUN cargo build --release --locked --bin suyori-plugin-enrichment-aniskip

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=builder /src/target/release/suyori-plugin-enrichment-aniskip /usr/local/bin/suyori-plugin-enrichment-aniskip
USER 65532:65532
EXPOSE 8081
ENTRYPOINT ["/usr/local/bin/suyori-plugin-enrichment-aniskip"]
