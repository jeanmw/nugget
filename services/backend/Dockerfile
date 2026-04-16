# --- build stage ---
FROM node:20-alpine AS build
RUN apk add --no-cache python3 make g++ sqlite-dev
WORKDIR /app

RUN corepack enable && corepack prepare pnpm@9.12.0 --activate

COPY package.json ./
RUN pnpm install --ignore-workspace

COPY tsconfig.json ./
COPY src ./src
COPY migrations ./migrations

RUN pnpm run build

# --- runtime stage ---
FROM node:20-alpine AS runtime
RUN apk add --no-cache sqlite
WORKDIR /app

RUN corepack enable && corepack prepare pnpm@9.12.0 --activate

COPY package.json ./
RUN pnpm install --prod --ignore-workspace && pnpm store prune

COPY --from=build /app/dist ./dist
COPY --from=build /app/migrations ./migrations

ENV NODE_ENV=production
ENV PORT=8787
# Fly.io volume mounted at /data
ENV DATABASE_URL=/data/discovery.db

EXPOSE 8787

CMD ["node", "dist/server.js"]
