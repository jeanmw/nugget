import { Link } from "react-router-dom";
import { motion } from "framer-motion";

export default function Home(): JSX.Element {
  return (
    <div className="flex min-h-screen flex-col items-center justify-center bg-surface-0 px-8">
      <motion.div
        initial={{ opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.4, ease: [0.2, 0.8, 0.2, 1] }}
        className="flex max-w-md flex-col items-center text-center"
      >
        <div className="mb-8 flex items-center gap-2 text-text-faint">
          <span className="h-1.5 w-1.5 rounded-full bg-accent" />
          <span className="text-[10px] uppercase tracking-[0.24em]">
            Discovery
          </span>
        </div>
        <h1 className="font-serif text-4xl leading-tight text-text-primary">
          Ready when you are.
        </h1>
        <p className="mt-4 text-sm leading-relaxed text-text-muted">
          Start a session before your call. Discovery listens silently, nudges
          you when you slip into leading questions, and produces a Methodology
          Audit when you hang up.
        </p>

        <div className="mt-10 flex items-center gap-3 rounded-full border border-border-subtle bg-surface-1 px-5 py-3 text-sm text-text-muted">
          <kbd className="rounded bg-surface-2 px-2 py-0.5 font-mono text-[11px] text-text-primary">
            ⌘⇧M
          </kbd>
          <span>to start a session</span>
        </div>

        <Link
          to="/settings"
          className="mt-10 text-xs uppercase tracking-[0.12em] text-text-faint hover:text-text-muted"
        >
          Settings
        </Link>
      </motion.div>
    </div>
  );
}
