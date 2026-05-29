import { motion } from "framer-motion";
import Button from "@/components/Button";

/** localStorage flag — presence (any value) means the user has clicked
 *  past the welcome screen at least once. Cleared along with
 *  `nugget.onboardingSeen` when testing a fresh-user flow. */
export const WELCOME_FLAG_KEY = "nugget.welcomeSeen";

interface WelcomeGateProps {
  onContinue: () => void;
}

/** First screen on a fresh install — value-prop before friction. Shows
 *  only the welcome line + tagline + Continue so the legal modal isn't
 *  competing for attention. Persists the flag on click so subsequent
 *  launches go straight to the TOS gate. */
export default function WelcomeGate({
  onContinue,
}: WelcomeGateProps): JSX.Element {
  function handleContinue(): void {
    try {
      window.localStorage.setItem(WELCOME_FLAG_KEY, String(Date.now()));
    } catch {
      /* localStorage unavailable — gate just re-shows on next launch */
    }
    onContinue();
  }

  return (
    <div className="fixed inset-0 z-[100] flex items-center justify-center bg-surface-0 px-8">
      <motion.div
        initial={{ opacity: 0, y: 12 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.4, ease: "easeOut" }}
        className="flex w-full max-w-xl flex-col items-center text-center"
      >
        <h1 className="font-serif text-5xl leading-tight text-text-primary">
          Strike gold in every conversation.
        </h1>
        <p className="mt-5 text-lg leading-relaxed text-text-muted">
          A live coach for any call that matters: it nudges you in the moment
          and writes up coaching after. Start with a ready-made mode like
          discovery, sales, or fundraising, or define your own.
        </p>
        <div className="mt-12">
          <Button onClick={handleContinue}>Continue</Button>
        </div>
      </motion.div>
    </div>
  );
}
