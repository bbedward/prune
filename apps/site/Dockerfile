# The site (apps/site), as static files behind static-web-server. It needs nothing from outside
# its folder, so that is the build's context: docker build apps/site

FROM node:24-bookworm-slim AS build
RUN npm install -g pnpm@12.9.1
WORKDIR /app
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY . ./
RUN pnpm build

FROM joseluisq/static-web-server:2.44.0
LABEL org.opencontainers.image.source=https://github.com/bbedward/prune
COPY --from=build /app/dist /public
COPY server.toml /server.toml
ENV SERVER_CONFIG_FILE=/server.toml
EXPOSE 3000
