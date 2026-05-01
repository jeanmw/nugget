import { useState } from "react";
import { useNavigate } from "react-router-dom";
import { TOS_TEXT, PP_TEXT } from "@/lib/legal";

type Tab = "tos" | "pp";

export default function Legal(): JSX.Element {
  const navigate = useNavigate();
  const [activeTab, setActiveTab] = useState<Tab>("tos");

  const documentText = activeTab === "tos" ? TOS_TEXT : PP_TEXT;

  return (
    <div className="min-h-screen bg-surface-0 px-10 py-8">
      <div className="mx-auto max-w-xl">
        <button
          onClick={() => navigate(-1)}
          className="mb-4 flex items-center gap-1 text-sm text-text-faint transition-colors hover:text-text-primary"
        >
          <span className="text-lg leading-none">&larr;</span> Back
        </button>
        <h1 className="text-base font-semibold text-text-primary">
          Terms &amp; Privacy
        </h1>

        <div className="mt-3 flex gap-px">
          <button
            type="button"
            onClick={() => setActiveTab("tos")}
            className={`rounded-t px-3 py-1.5 text-[11px] font-medium transition-colors ${
              activeTab === "tos"
                ? "bg-surface-1 text-text-primary"
                : "text-text-faint hover:text-text-muted"
            }`}
          >
            Terms of Service
          </button>
          <button
            type="button"
            onClick={() => setActiveTab("pp")}
            className={`rounded-t px-3 py-1.5 text-[11px] font-medium transition-colors ${
              activeTab === "pp"
                ? "bg-surface-1 text-text-primary"
                : "text-text-faint hover:text-text-muted"
            }`}
          >
            Privacy Policy
          </button>
        </div>

        <div className="rounded rounded-tl-none border border-border-subtle bg-surface-1 p-4 overflow-y-auto max-h-[70vh]">
          <pre className="whitespace-pre-wrap text-[13px] leading-[1.55] text-text-muted" style={{ fontFamily: "var(--font-sans)" }}>
            {documentText}
          </pre>
        </div>
      </div>
    </div>
  );
}
