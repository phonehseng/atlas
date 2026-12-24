# atlas for a nas: built in one container, run in another that holds nothing but the program
# build it from the top folder of the repository, because it shares code with the windows version
FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev gcc
WORKDIR /atlas/server
COPY server/Cargo.toml server/Cargo.lock ./
# the libraries on their own first. they are kept, so a change to atlas itself builds in a fraction of the time
RUN mkdir src && echo "fn main() {}" > src/main.rs && cargo build --release --locked && rm -r src
COPY native/src ../native/src
COPY server/src src
COPY server/web web
# a new date, or cargo takes the empty program from above for the finished one
RUN touch src/main.rs && cargo build --release --locked

# only for trying things out: docker build --target test
FROM build AS test
RUN cargo test --locked

FROM scratch
COPY --from=build /atlas/server/target/release/atlas-server /atlas-server
USER 1000:1000
EXPOSE 8700-8705
ENTRYPOINT ["/atlas-server"]
