import Link from 'next/link'

export const metadata = {
  title: 'Rithub vs GitHub — Ritgram',
  description:
    'A plain, fact-checked comparison: Rithub (self-hosted code host) + Ritgram (the social layer on top) versus GitHub.',
}

export default function RithubVsGitHubPage() {
  return (
    <div className="max-w-3xl mx-auto py-16 px-4">
      <h1 className="text-4xl font-bold mb-4">Rithub + Ritgram vs GitHub</h1>
      <p className="text-lg text-muted mb-10">
        GitHub hid our account with no warning and no way to appeal in time. We moved our own
        repos to our own host the same week. Here is the honest comparison, point by point — no
        exaggeration, only what we have actually verified ourselves.
      </p>

      <div className="space-y-10">
        <section>
          <h2 className="text-2xl font-bold mb-3">1. Who can disable your account</h2>
          <p className="text-muted">
            GitHub can suspend or hide any account at any time, with no appeal that resolves fast
            enough to matter. It happened to ours. Rithub runs on our own server at{' '}
            <a
              href="https://git.ereboslab.com"
              className="text-primary underline"
              target="_blank"
              rel="noreferrer"
            >
              git.ereboslab.com
            </a>
            . Nobody but us decides who stays and who goes. If this already happened to you,
            see{' '}
            <Link href="/docs/github-account-suspended" className="text-primary underline">
              what to do if GitHub flagged or suspended your account
            </Link>
            .
          </p>
        </section>

        <section>
          <h2 className="text-2xl font-bold mb-3">2. Price</h2>
          <p className="text-muted">
            Rithub has no per-seat or per-org billing — it runs on infrastructure we already pay
            for, so hosting your own repos on it costs nothing extra. GitHub&apos;s free tier
            covers plenty, but its Team and Enterprise plans bill per seat once a group needs
            private collaboration at scale. Self-hosting removes that line item entirely.
          </p>
        </section>

        <section>
          <h2 className="text-2xl font-bold mb-3">3. Moving your code over</h2>
          <p className="text-muted mb-3">
            A full mirror — every branch, every tag, every commit — moves in one command each
            way:
          </p>
          <pre className="bg-[var(--background-secondary)] border border-[var(--border)] rounded-lg p-4 text-sm overflow-x-auto">
{`git clone --mirror https://github.com/you/your-repo.git
cd your-repo.git
git push --mirror https://git.ereboslab.com/you/your-repo.git`}
          </pre>
          <p className="text-muted mt-3">
            We moved 14 of our own repos this way. Same commit SHA on both sides, verified while
            logged out — under 2 minutes per repo, not a partial export.
          </p>
        </section>

        <section>
          <h2 className="text-2xl font-bold mb-3">4. A social feed for code</h2>
          <p className="text-muted">
            GitHub never built a real feed across hosts — just a static profile page. Ritgram is
            one feed and portfolio that reads activity from both Rithub and GitHub repos:
            profile, followers, activity, a page you can actually show off. It is early and
            still growing, but it is live and database-backed today, not a mockup.
          </p>
        </section>

        <section>
          <h2 className="text-2xl font-bold mb-3">What we are not claiming</h2>
          <p className="text-muted">
            Rithub does not yet match every GitHub feature (GitHub Actions marketplace scale,
            GitHub&apos;s enterprise compliance tooling, its sheer third-party ecosystem). What
            it does today: host real git repos with issues, pull requests, and a working API,
            under a server we control. We would rather undersell this than oversell it.
          </p>
        </section>

        <section>
          <h2 className="text-2xl font-bold mb-3">Try it</h2>
          <p className="text-muted mb-4">
            Create a free Ritgram account, add your GitHub username, and your public repos and
            activity show up on your profile right away — no token needed. Moving the code
            itself onto Rithub is the one mirror command above, whenever you are ready.
          </p>
          <Link
            href="/register"
            className="inline-block px-6 py-3 rounded-lg bg-[var(--primary)] text-white font-semibold"
          >
            Get started free
          </Link>
          <p className="text-sm text-muted mt-4">
            Full import walkthrough:{' '}
            <Link href="/docs/import-from-github" className="text-primary underline">
              ritgram.ereboslab.com/docs/import-from-github
            </Link>
          </p>
        </section>
      </div>
    </div>
  )
}
