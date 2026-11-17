FROM node:20-alpine AS base

# --- Dependencies ---
FROM base AS deps
WORKDIR /app
COPY package.json package-lock.json* ./
# Use `npm install` (not `npm ci`) — gitgram/web is an npm-workspace member, so its
# standalone lockfile can drift from package.json; install tolerates that and resolves
# the full dependency tree for the isolated image build.
RUN npm install --ignore-scripts --no-audit --no-fund

# --- Builder ---
FROM base AS builder
WORKDIR /app
COPY --from=deps /app/node_modules ./node_modules
COPY . .
ENV NEXT_TELEMETRY_DISABLED=1
# NEXT_PUBLIC_* vars are inlined into the client bundle at build time by Next.js --
# setting them only as a runtime `environment:` on the container (as the root
# docker-compose.yml does) has no effect on already-built client JS, so every
# browser falls back to the http://localhost:4000 default and gets
# ERR_CONNECTION_REFUSED. Accept them as build args so a real deploy can pass
# the real public API/WS origin.
ARG NEXT_PUBLIC_API_URL
ARG NEXT_PUBLIC_WS_URL
ENV NEXT_PUBLIC_API_URL=${NEXT_PUBLIC_API_URL}
ENV NEXT_PUBLIC_WS_URL=${NEXT_PUBLIC_WS_URL}
# "Sign in with Rithub" OAuth2 (added 2026-11-17) — same build-time-inlining
# requirement as the API/WS URLs above.
ARG NEXT_PUBLIC_GITEA_CLIENT_ID
ARG NEXT_PUBLIC_GITEA_BASE_URL
ENV NEXT_PUBLIC_GITEA_CLIENT_ID=${NEXT_PUBLIC_GITEA_CLIENT_ID}
ENV NEXT_PUBLIC_GITEA_BASE_URL=${NEXT_PUBLIC_GITEA_BASE_URL}
RUN npm run build

# --- Production ---
FROM base AS runner
WORKDIR /app
ENV NODE_ENV=production
ENV NEXT_TELEMETRY_DISABLED=1
ENV PORT=3000
ENV HOSTNAME="0.0.0.0"

RUN addgroup --system --gid 1001 nodejs && \
    adduser --system --uid 1001 nextjs

COPY --from=builder /app/public ./public
COPY --from=builder --chown=nextjs:nodejs /app/.next/standalone ./
COPY --from=builder --chown=nextjs:nodejs /app/.next/static ./.next/static

USER nextjs
EXPOSE 3000

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD wget -qO- http://localhost:3000/ || exit 1

CMD ["node", "server.js"]
