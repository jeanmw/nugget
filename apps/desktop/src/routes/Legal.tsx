import { useState } from "react";
import { useNavigate } from "react-router-dom";
import { TOS_TEXT, PP_TEXT } from "@/lib/legal";

type Tab = "tos" | "pp";

export default function Legal(): JSX.Element {
  const navigate = useNavigate();
  const [activeTab, setActiveTab] = useState<Tab>("tos");

  const documentText = activeTab === "tos" ? TOS_TEXT : PP_TEXT;

  return (
    <div className="flex min-h-screen flex-col bg-surface-0">
      <div className="flex-shrink-0 px-10 pt-8 pb-4">
        <button
          onClick={() => navigate(-1)}
          className="mb-4 flex items-center gap-1 text-sm text-text-faint transition-colors hover:text-text-primary"
        >
          <span className="text-lg leading-none">&larr;</span> Back
        </button>
        <h1 className="font-serif text-4xl text-text-primary">
          Terms &amp; Privacy
        </h1>

        <div className="mt-4 flex gap-1 rounded-lg bg-surface-1 p-1 w-fit">
          <button
            type="button"
            onClick={() => setActiveTab("tos")}
            className={`rounded-md px-4 py-1.5 text-xs font-medium transition-colors ${
              activeTab === "tos"
                ? "bg-surface-2 text-text-primary"
                : "text-text-faint hover:text-text-muted"
            }`}
          >
            Terms of Service
          </button>
          <button
            type="button"
            onClick={() => setActiveTab("pp")}
            className={`rounded-md px-4 py-1.5 text-xs font-medium transition-colors ${
              activeTab === "pp"
                ? "bg-surface-2 text-text-primary"
                : "text-text-faint hover:text-text-muted"
            }`}
          >
            Privacy Policy
          </button>
        </div>
      </div>

      <div className="flex-1 overflow-y-auto px-10 py-6">
        <div className="mx-auto max-w-3xl rounded-xl border border-border-subtle bg-surface-1 p-8">
          <pre className="whitespace-pre-wrap font-sans text-sm leading-relaxed text-text-muted">
            {documentText}
          </pre>
        </div>
      </div>
    </div>
  );
}
