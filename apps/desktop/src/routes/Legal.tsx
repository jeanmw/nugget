import { useState } from "react";
import { TOS_TEXT, PP_TEXT } from "@/lib/legal";
import PageHeader from "@/components/PageHeader";
import Breadcrumb from "@/components/Breadcrumb";

type Tab = "tos" | "pp";

export default function Legal(): JSX.Element {
  const [activeTab, setActiveTab] = useState<Tab>("tos");

  const documentText = activeTab === "tos" ? TOS_TEXT : PP_TEXT;

  return (
    <>
      <PageHeader
        title="Help"
        subtitle="Terms of Service and Privacy Policy"
        leading={<Breadcrumb items={[{ label: "Home", to: "/" }, { label: "Help" }]} />}
      />
      <div className="bg-surface-0 px-10 py-8">
        <div className="mx-auto max-w-xl">
          <div className="flex gap-px">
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
            <pre
              className="whitespace-pre-wrap text-[13px] leading-[1.55] text-text-muted"
              style={{ fontFamily: "var(--font-sans)" }}
            >
              {documentText}
            </pre>
          </div>
        </div>
      </div>
    </>
  );
}
