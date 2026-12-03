# syntax=docker/dockerfile:1
#
# gitgram backend — production image on a glibc (Debian) base.
#
# A glibc base (not Alpine/musl) is required because @tensorflow/tfjs-node ships
# prebuilt native binaries that link the glibc dynamic loader (ld-linux) and
# libtensorflow; on Alpine they fail to dlopen. node:20-bookworm-slim provides
# the loader + shared libs, so NSFW detection runs for real (no stubbing).

# ── Build stage ──────────────────────────────────────────────────────────────
FROM node:20-bookworm-slim AS builder

WORKDIR /app

# Toolchain for native modules + Prisma/openssl + tfjs postinstall (curl/ca-certs
# to download libtensorflow, python3/make/g++ for node-gyp builds).
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl openssl python3 make g++ \
    && rm -rf /var/lib/apt/lists/*

COPY package.json package-lock.json* tsconfig.json ./

# `npm ci` (not `npm install`), WITH lifecycle scripts so @tensorflow/tfjs-node
# downloads its native libtensorflow binary for this platform. `npm install`
# against an existing, fully-pinned lockfile is not actually deterministic
# across npm versions/registry state: reproduced live on railyard-box
# 2026-12-03 rebuilding this unchanged tree — a plain `npm install` resolved
# express to 5.3.0 and @types/express-serve-static-core to 4.19.9, instead of
# the 5.1.0/5.1.0 this package-lock.json pins (confirmed via `npm install`
# locally and in a freshly-pulled node:20-bookworm-slim, both of which DID
# honor the lock). That drift alone made ~570 pre-existing `req.query`/
# `req.params` call sites across the controller/route layer fail `tsc` under
# the stricter 4.19.9 typings, even though the code type-checks cleanly
# against what's actually committed. `npm ci` always installs exactly what
# package-lock.json says (and hard-fails instead of silently drifting if the
# lock and package.json ever disagree), removing this class of bug outright.
RUN npm ci --no-audit --no-fund

COPY . .

RUN npx prisma generate
RUN npm run build

# ── Production stage ─────────────────────────────────────────────────────────
FROM node:20-bookworm-slim AS runner

WORKDIR /app

# Runtime libs: ffmpeg/ffprobe for video thumbnails, openssl for Prisma,
# libgomp1 for tfjs-node's OpenMP runtime.
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates ffmpeg openssl libgomp1 \
    && rm -rf /var/lib/apt/lists/*

ENV NODE_ENV=production
ENV PORT=4000

# Non-root user + writable runtime dirs (winston file transport writes /app/logs).
# Created BEFORE the large COPYs below (not via a later `chown -R /app`): on
# overlayfs, a chown -R over an already-populated multi-GB directory forces a
# full copy-up of every file into a new layer, silently doubling the image
# size (~1.5GB wasted on this image). COPY --chown stamps ownership as part of
# the copy itself, so no duplicate layer is created.
RUN groupadd -g 1001 nodejs && useradd -u 1001 -g nodejs -m nodejs \
    && mkdir -p /app/logs /app/uploads && chown -R nodejs:nodejs /app

# Reuse the builder's fully-installed node_modules (tfjs native binary + devDeps
# such as swagger-ui-express that the NODE_ENV=development compose run enables),
# plus the compiled output and Prisma client/schema.
COPY --from=builder --chown=nodejs:nodejs /app/node_modules ./node_modules
COPY --from=builder --chown=nodejs:nodejs /app/dist ./dist
COPY --from=builder --chown=nodejs:nodejs /app/prisma ./prisma
COPY --from=builder --chown=nodejs:nodejs /app/package.json ./package.json

USER nodejs

EXPOSE 4000

HEALTHCHECK --interval=30s --timeout=3s --start-period=15s --retries=3 \
  CMD node -e "require('http').get('http://localhost:' + (process.env.PORT || 4000) + '/health', (r) => {process.exit(r.statusCode === 200 ? 0 : 1)})"

CMD ["node", "dist/index.js"]
