import Link from 'next/link'

export const metadata = {
  title: 'GitHub account suspended or flagged? Move your code today — Ritgram',
  description:
    'If GitHub flagged, suspended, or disabled your account, your repos are stuck behind a login you may not get back. Here is what to do right now.',
}

export default function GitHubAccountSuspendedPage() {
  return (
    <div className="max-w-3xl mx-auto py-16 px-4">
      <h1 className="text-4xl font-bold mb-4">GitHub flagged or suspended your account</h1>
      <p className="text-lg text-muted mb-10">
        This happened to us too — no warning, no reachable human, and an appeal that does not
        resolve on any timeline you can plan around. If you still have any working access
        (even read-only, even a local clone), move now rather than wait on a support ticket.
      </p>

      <div className="space-y-10">
        <section>
          <h2 className="text-2xl font-bold mb-3">First: do you still have access to anything?</h2>
          <ul className="space-y-2 text-muted list-disc list-inside">
            <li>
              <strong>A local clone on your own machine</strong> — this is the most common case
              and the easiest to recover from. Your full history is already on disk; you just
              need somewhere else to push it.
            </li>
            <li>
              <strong>Read-only web access</strong> (you can view repos but not push) — clone
              over HTTPS while that still works, then move.
            </li>
            <li>
              <strong>No access at all</strong> (account fully locked) — check for any
              collaborator who still has a local clone or a fork; a fork under someone else's
              account often survives even when the original account is suspended.
            </li>
          </ul>
        </section>

        <section>
          <h2 className="text-2xl font-bold mb-3">Move it to Rithub, your own host</h2>
          <p className="text-muted mb-3">
            Rithub is a git host we run ourselves at{' '}
            <a
              href="https://git.ereboslab.com"
              className="text-primary underline"
              target="_blank"
              rel="noreferrer"
            >
              git.ereboslab.com
            </a>
            . Nobody can flag or suspend your account there but us, and we have no reason to.
            Create an account (one image captcha, no waiting on email approval, no appeal
            queue) and push:
          </p>
          <pre className="bg-[var(--background-secondary)] border border-[var(--border)] rounded-lg p-4 text-sm overflow-x-auto">
{`# from a local clone you still have:
cd your-repo
git remote add rithub https://git.ereboslab.com/you/your-repo.git
git push rithub --all
git push rithub --tags`}
          </pre>
          <p className="text-muted mt-3">
            If you only have a GitHub URL that still loads (read-only), mirror it directly with
            Rithub's built-in migration tool instead of the command line: create your account,
            click <strong>+ → New Migration → GitHub</strong>, paste the URL, click{' '}
            <strong>Migrate Repository</strong>. We tested this against a real public repo —
            full commit history, branches, and tags came over in under a minute, no terminal
            needed.
          </p>
        </section>

        <section>
          <h2 className="text-2xl font-bold mb-3">Keep your profile and activity visible too</h2>
          <p className="text-muted">
            Once your code is safe on Rithub, add it to{' '}
            <Link href="/register" className="text-primary underline">
              Ritgram
            </Link>{' '}
            so you still have a public profile and activity feed to point people at — a
            suspended GitHub account usually takes your profile page down with it.
          </p>
        </section>

        <section>
          <h2 className="text-2xl font-bold mb-3">If the appeal does come back through</h2>
          <p className="text-muted">
            Keep both. There is no lock-in on Rithub — standard git remotes, no proprietary
            format, no exit fee. Push to both until you decide. Full point-by-point comparison:{' '}
            <Link href="/docs/rithub-vs-github" className="text-primary underline">
              Rithub vs GitHub
            </Link>
            .
          </p>
        </section>

        <section>
          <h2 className="text-2xl font-bold mb-3">What we are not claiming</h2>
          <p className="text-muted">
            We cannot get your GitHub account back — only GitHub can do that. What we can do is
            make sure a suspension never again means your code and history are unreachable.
          </p>
        </section>

        <section>
          <h2 className="text-2xl font-bold mb-3">Questions</h2>
          <p className="text-muted">
            Email{' '}
            <a href="mailto:hello@ritgram.ereboslab.com" className="text-primary underline">
              hello@ritgram.ereboslab.com
            </a>{' '}
            — we moved our own repos out of a suspended account this same week and will help
            you move yours.
          </p>
        </section>
      </div>
    </div>
  )
}
