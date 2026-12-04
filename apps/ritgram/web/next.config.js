/** @type {import('next').NextConfig} */
const nextConfig = {
  output: 'standalone',
  reactStrictMode: true,
  eslint: {
    ignoreDuringBuilds: true,
  },
  experimental: {
    missingSuspenseWithCSRBailout: false,
  },
  images: {
    // Posts link to any external site (scribase.com, oxhanatelier.com, etc.)
    // and Ritgram renders an OG-image preview for each one via next/image --
    // the old allowlist (localhost + gitgram.app only) 400'd every preview
    // whose link wasn't one of those two hosts (RIT-PH follow-up,
    // 2026-12-04, confirmed live: GET /_next/image?url=...scribase.com...
    // -> 400). A social app can't maintain a fixed per-domain allowlist, so
    // this widens to any https host; deviceSizes/imageSizes stay at Next's
    // own bounded defaults (no raw passthrough, no arbitrary output size).
    remotePatterns: [
      { protocol: 'http', hostname: 'localhost' },
      { protocol: 'https', hostname: '**' },
    ],
  },
  env: {
    NEXT_PUBLIC_API_URL: process.env.NEXT_PUBLIC_API_URL || 'http://localhost:4000/api',
    NEXT_PUBLIC_GITHUB_CLIENT_ID: process.env.NEXT_PUBLIC_GITHUB_CLIENT_ID,
  },
}

module.exports = nextConfig
