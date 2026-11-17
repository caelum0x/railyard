'use client'

import { motion } from 'framer-motion'

export default function AuthLayout({
  children,
}: {
  children: React.ReactNode
}) {
  return (
    <div className="min-h-screen w-full flex flex-col lg:flex-row bg-background overflow-hidden">
      {/* Hero Section - Left Side */}
      <motion.div 
        initial={{ opacity: 0, x: -20 }}
        animate={{ opacity: 1, x: 0 }}
        transition={{ duration: 0.6 }}
        className="hidden lg:flex lg:w-1/2 relative bg-primary/10 p-12 items-center justify-center overflow-hidden"
      >
        {/* Animated Background Grid */}
        <div className="absolute inset-0 opacity-20">
          <div className="absolute inset-0" style={{
            backgroundColor: 'transparent'
          }} />
        </div>

        {/* Gradient Orbs */}
        <div className="absolute top-20 left-20 w-72 h-72 bg-primary/20 rounded-full blur-3xl animate-pulse" />
        <div className="absolute bottom-20 right-20 w-96 h-96 bg-accent/20 rounded-full blur-3xl animate-pulse" style={{ animationDelay: '1s' }} />

        {/* Content */}
        <div className="relative z-10 max-w-lg space-y-6">
          <div className="space-y-4">
            <div className="inline-flex items-center gap-2 px-4 py-2 rounded-full bg-primary/10 border border-primary/20">
              <span className="w-2 h-2 bg-accent rounded-full animate-pulse" />
              <span className="text-sm text-foreground-secondary">Built for developers</span>
            </div>
            
            <h1 className="text-5xl font-bold text-foreground leading-tight">
              Where Code<br />
              Becomes<br />
              <span className="text-primary">
                Community
              </span>
            </h1>
            
            <p className="text-lg text-foreground-secondary leading-relaxed">
              Showcase your projects, discover new tools, and connect with developers from around the world.
            </p>
          </div>

          {/* Feature List */}
          <div className="space-y-3">
            {[
              'Share GitHub projects as social posts',
              'Discover trending repositories',
              'Connect with developers globally',
              'Build your coding portfolio'
            ].map((text, i) => (
              <motion.div
                key={i}
                initial={{ opacity: 0, x: -20 }}
                animate={{ opacity: 1, x: 0 }}
                transition={{ delay: 0.2 + i * 0.1 }}
                className="flex items-center gap-3 text-foreground-secondary"
              >
                <svg className="w-5 h-5 text-primary flex-shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor" aria-hidden="true">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M5 13l4 4L19 7" />
                </svg>
                <span>{text}</span>
              </motion.div>
            ))}
          </div>
        </div>
      </motion.div>

      {/* Auth Form - Right Side */}
      <motion.div 
        initial={{ opacity: 0, x: 20 }}
        animate={{ opacity: 1, x: 0 }}
        transition={{ duration: 0.6 }}
        className="flex-1 flex items-center justify-center p-6 lg:p-12 bg-background-dark"
      >
        <div className="w-full max-w-md">
          {children}
        </div>
      </motion.div>
    </div>
  )
}

