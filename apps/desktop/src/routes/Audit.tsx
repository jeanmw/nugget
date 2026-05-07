import { useCallback, useState } from "react";
import { useParams } from "react-router-dom";
import ExportMenu from "@/components/ExportMenu";
import PageHeader from "@/components/PageHeader";
import Breadcrumb from "@/components/Breadcrumb";
import CoachingReport from "@/components/CoachingReport";
import type { Audit as AuditType } from "@/lib/types";

export default function Audit(): JSX.Element {
  const { id } = useParams<{ id: string }>();
  const [sessionTitle, setSessionTitle] = useState<string | null>(null);
  const [hasAudit, setHasAudit] = useState(false);

  const handleAuditReady = useCallback((audit: AuditType | null) => {
    setHasAudit(audit !== null);
  }, []);

  return (
    <>
      <PageHeader
        title="Coaching report"
        subtitle={sessionTitle ?? undefined}
        leading={
          <Breadcrumb
            items={[
              { label: "Home", to: "/" },
              { label: "Reports", to: "/reports" },
              { label: sessionTitle ?? "Coaching report" },
            ]}
          />
        }
        actions={
          <ExportMenu
            sessionId={id ?? null}
            sessionTitle={sessionTitle}
            hasAudit={hasAudit}
            variant="ghost"
          />
        }
      />
      <div className="bg-surface-0">
        {id && (
          <CoachingReport
            sessionId={id}
            onSessionTitleLoaded={setSessionTitle}
            onAuditReady={handleAuditReady}
          />
        )}
      </div>
    </>
  );
}
