# The image orkestr8R's own jobs run in: Rust for ork, Node for the web UI in web/.
#
#   docker build -f scripts/sandbox.Dockerfile -t ork-dev web
#
# A job's container has no network, so the web packages are in the image, at /node_modules: Node looks
# for packages in every folder above the one it runs in. Build it again when web/package.json changes.
FROM node:24-trixie-slim AS node

FROM rust:1.99.1
COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/lib/node_modules /usr/local/lib/node_modules
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
 && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx
COPY package.json package-lock.json /tmp/web/
RUN cd /tmp/web && npm ci --no-audit --no-fund && mv node_modules / && rm -rf /tmp/web /root/.npm
