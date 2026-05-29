import { useCallback, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import Button from "@/components/Button";
import ExportMenu from "@/components/ExportMenu";
import PageHeader from "@/components/PageHeader";
import Breadcrumb from "@/components/Breadcrumb";
import CoachingReport from "@/components/CoachingReport";
import type { Audit as AuditType } from "@/lib/types";

export default function Audit(): JSX.Element {
  const { id } = useParams<{ id: string }>();
  const navigate = useNavigate();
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
              ...(sessionTitle && id
                ? [{ label: sessionTitle, to: `/session/${id}` }]
                : []),
              { label: "Coaching report" },
            ]}
          />
        }
        actions={
          <>
            {id && (
              <Button
                size="sm"
                variant="secondary"
                onClick={() => navigate(`/session/${id}`)}
                title="Open the full call view (transcript, summary, follow-up email)"
              >
                Open call
              </Button>
            )}
            <ExportMenu
              sessionId={id ?? null}
              sessionTitle={sessionTitle}
              hasAudit={hasAudit}
              variant="secondary"
            />
          </>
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
