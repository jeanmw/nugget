import type {
  AuditHighlight,
  CustomAudit,
  DiscoveryAudit,
  FlexAudit,
  FundraisingAudit,
  MeddicCoverage,
  MeddicElement,
  SalesAudit,
} from "@/lib/types";

export const WIN: AuditHighlight = {
  kind: "win",
  headline: "You anchored on a real past incident.",
  quote: "we lost two days in March re-keying it",
  commentary: "This was your best moment. It grounded the pain in fact.",
};

export const MISS: AuditHighlight = {
  kind: "miss",
  headline: "You took a hypothetical as proof of demand.",
  quote: "yeah we'd definitely pay for that",
  commentary: "Future-tense promises are not evidence.",
};

export function discoveryAudit(
  over: Partial<DiscoveryAudit> = {},
): DiscoveryAudit {
  return {
    id: "aud_1",
    sessionId: "s1",
    createdAt: "2026-07-24T00:00:00Z",
    mode: "discovery",
    headline: "You got real evidence but never tested willingness to pay.",
    summary: "- You spoke 41% of the time.\n- You never asked about budget.",
    scorecard: {
      specificityScore: 0.5,
      pastEvidenceScore: 0.5,
      founderTalkRatio: 0.4,
      leadingQuestionRate: 0.1,
      hypotheticalAcceptanceRate: 0.2,
    },
    highlights: [WIN, MISS],
    missedFollowups: [
      { prompt: "What do you pay today?", rationale: "Anchors the budget." },
    ],
    recommendedNextQuestions: ["Walk me through the last time this broke."],
    ...over,
  };
}

function meddicElement(): MeddicElement {
  return { status: "absent", evidence: "", gap: "no metrics discussed" };
}

function meddic(): MeddicCoverage {
  return {
    metrics: meddicElement(),
    economicBuyer: meddicElement(),
    decisionCriteria: meddicElement(),
    decisionProcess: meddicElement(),
    identifyPain: meddicElement(),
    champion: meddicElement(),
  };
}

export function salesAudit(over: Partial<SalesAudit> = {}): SalesAudit {
  return {
    id: "aud_2",
    sessionId: "s2",
    createdAt: "2026-07-24T00:00:00Z",
    mode: "sales",
    headline: "You demoed before you qualified.",
    summary: "- You led with features.",
    callQualityScorecard: {
      founderTalkRatio: 0.6,
      questionToStatementRatio: 0.3,
      preliminariesShare: 0.1,
      leadingQuestionRate: 0.2,
    },
    meddicCoverage: meddic(),
    spinFlow: {
      situationQuestionCount: 1,
      problemQuestionCount: 1,
      implicationQuestionCount: 0,
      needPayoffQuestionCount: 0,
      skippedImplicationInstances: 1,
      comment: "You skipped implication entirely.",
    },
    commitmentSecured: {
      time: null,
      reputation: null,
      money: null,
      level: 0,
      levelLabel: "none",
    },
    nextStepCaptured: { captured: false, what: null, when: null, who: null },
    highlights: [WIN, MISS],
    recommendedNextQuestions: ["Who signs off on this?"],
    followupEmailContext: {
      primaryMissedElement: "economicBuyer",
      suggestedFollowupType: "surface_missed_element",
    },
    ...over,
  };
}

export function fundraisingAudit(
  over: Partial<FundraisingAudit> = {},
): FundraisingAudit {
  return {
    id: "aud_3",
    sessionId: "s3",
    createdAt: "2026-07-24T00:00:00Z",
    mode: "fundraising",
    headline: "You never named the wedge.",
    investorResponse: {
      engagementTrajectory: "Warm early, flat after the pricing slide.",
      specificQuestionsAsked: ["How do you acquire customers?"],
      concernsRaised: ["Crowded market"],
      dispositionRead: "Soft pass without a clear no.",
    },
    behavioralObservations: [
      {
        timestamp: "10:02",
        observation: "You spoke over the first objection.",
        quote: "well actually",
      },
    ],
    unvoicedConcerns: [
      { concern: "Distribution", reasoning: "Never asked how you reach users." },
    ],
    recommendedFollowupActions: ["Send the cohort chart."],
    whatToDoDifferently: ["Lead with the wedge."],
    highlights: [WIN, MISS],
    recommendedNextQuestions: ["What would you need to see to lead?"],
    followupEmailContext: {
      suggestedFollowupType: "recap",
      nextStepCaptured: false,
      objectionsToAddress: ["Crowded market"],
      specificMaterialsRequested: [],
      meetingOutcomeRead: "soft pass",
    },
    ...over,
  };
}

export function customAudit(over: Partial<CustomAudit> = {}): CustomAudit {
  return {
    id: "aud_4",
    sessionId: "s4",
    createdAt: "2026-07-24T00:00:00Z",
    mode: "custom",
    modeLabel: "VC Pitch Coach",
    headline: "You let your co-founder carry the room.",
    summary: "- You spoke 19% of the time.",
    vitals: { founderTalkRatio: 0.19, questionCount: 4 },
    ruleAssessments: [
      {
        ruleId: "VC-03",
        ruleName: "Insight handwave",
        arose: true,
        handling: "poorly",
        note: "Prior-company experience was cited without a named outcome.",
        quote: "what we have experience building. At our prior companies.",
      },
      {
        ruleId: "VC-01",
        ruleName: "TAM on a slide",
        arose: false,
        handling: "not_applicable",
        note: "No market-size figure was cited.",
        quote: "",
      },
      {
        ruleId: "VC-04",
        ruleName: "Traction, no base",
        arose: false,
        handling: "not_applicable",
        note: "No growth multiples were claimed.",
        quote: "",
      },
    ],
    highlights: [WIN, MISS],
    recommendedNextSteps: ["Ask who owns the budget."],
    ...over,
  };
}

export function flexAudit(over: Partial<FlexAudit> = {}): FlexAudit {
  return {
    id: "aud_5",
    sessionId: "s5",
    createdAt: "2026-07-24T00:00:00Z",
    mode: "flex",
    frame: "typed",
    callTypeLabel: "internal working session",
    headline: "You played a focused clarifier role.",
    summary: "- You spoke 16% of the time.",
    vitals: {
      talkRatio: 0.16,
      userQuestionCount: 17,
      counterpartQuestionCount: 164,
      durationSec: 3725,
    },
    observations: [
      {
        timestamp: "12:04",
        kind: "win",
        headline: "You turned a fuzzy thread into a concrete tactic.",
        quote: "what does perfect look like",
        commentary: "Noah called it fantastic.",
      },
      {
        timestamp: "31:10",
        kind: "miss",
        headline: "You ceded the strategic framing.",
        quote: "sure, whatever you think",
        commentary: "You had the context and stayed quiet.",
      },
      {
        timestamp: "40:00",
        kind: "neutral",
        headline: "The call ran long.",
        quote: "let's keep going",
        commentary: "Neutral context.",
      },
    ],
    openLoops: [{ text: "pricing follow-up", resolved: false }],
    nextStepsAssessment: "No owner was named for the spec.",
    recommendedNextSteps: ["Send the spec by Friday."],
    classification: {
      callType: "other",
      callTypeLabel: "internal working session",
      confidence: "medium",
      realCall: true,
      reasoning: "Internal team discussion, no external counterpart.",
    },
    ...over,
  };
}
