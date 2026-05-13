import { Resend } from 'resend';
import type { Logger } from '../logger.js';
import type { Config } from '../config.js';

export type MagicLinkPurpose = 'signin' | 'invite';

export interface BetaRequestSubmission {
  email: string;
  name: string;
  building?: string;
  heardFrom?: string;
}

// Where the marketing-site request-access form lands. Hardcoded
// rather than env-driven so changing the destination requires a
// reviewed deploy. To add a teammate: edit this array and ship.
export const BETA_REQUEST_RECIPIENTS = [
  'founder.personal@gmail.com',
  'cofounder.personal@gmail.com',
] as const;

// Sent as the From address on beta-request emails. The address
// itself is an inbound Cloudflare Email Routing alias on the
// nugget.rocks zone — for Resend to send AS it the nugget.rocks
// domain must be verified in Resend (SPF + DKIM + DMARC records).
export const BETA_REQUEST_FROM = 'Nugget <howdy@nugget.rocks>';

export interface Mailer {
  sendMagicLink(to: string, link: string, purpose: MagicLinkPurpose): Promise<void>;
  sendInviteMagicLink(
    to: string,
    link: string,
    workspaceName: string,
    inviterName: string,
  ): Promise<void>;
  sendBetaRequest(submission: BetaRequestSubmission): Promise<void>;
}

export class ConsoleMailer implements Mailer {
  constructor(private readonly log: Logger) {}

  async sendMagicLink(to: string, link: string, purpose: MagicLinkPurpose): Promise<void> {
    this.log.info({ to, purpose, link }, '[ConsoleMailer] magic link (dev-only)');
  }

  async sendInviteMagicLink(
    to: string,
    link: string,
    workspaceName: string,
    inviterName: string,
  ): Promise<void> {
    this.log.info(
      { to, link, workspaceName, inviterName },
      '[ConsoleMailer] invite magic link (dev-only)',
    );
  }

  async sendBetaRequest(submission: BetaRequestSubmission): Promise<void> {
    this.log.info(
      { to: BETA_REQUEST_RECIPIENTS, submission },
      '[ConsoleMailer] beta request (dev-only)',
    );
  }
}

export class ResendMailer implements Mailer {
  private readonly resend: Resend;

  constructor(
    apiKey: string,
    private readonly from: string,
    private readonly log: Logger,
  ) {
    this.resend = new Resend(apiKey);
  }

  async sendMagicLink(to: string, link: string, purpose: MagicLinkPurpose): Promise<void> {
    const subject =
      purpose === 'signin' ? 'Sign in to Nugget' : 'Your Nugget link';
    const html = signinEmailHtml(link);
    const text = `Click to sign in: ${link}\n\nThis link expires shortly. If you didn't request it, ignore this email.`;

    const result = await this.resend.emails.send({
      from: this.from,
      to,
      subject,
      html,
      text,
    });

    if (result.error) {
      this.log.error({ err: result.error, to, purpose }, 'Resend sendMagicLink failed');
      throw new Error(`Resend error: ${result.error.message}`);
    }
    this.log.debug({ to, purpose, id: result.data?.id }, 'Resend sendMagicLink ok');
  }

  async sendInviteMagicLink(
    to: string,
    link: string,
    workspaceName: string,
    inviterName: string,
  ): Promise<void> {
    const subject = `${inviterName} invited you to ${workspaceName} on Nugget`;
    const html = inviteEmailHtml(link, workspaceName, inviterName);
    const text = `${inviterName} invited you to join ${workspaceName} on Nugget.\n\nAccept: ${link}`;

    const result = await this.resend.emails.send({
      from: this.from,
      to,
      subject,
      html,
      text,
    });

    if (result.error) {
      this.log.error({ err: result.error, to, workspaceName }, 'Resend sendInviteMagicLink failed');
      throw new Error(`Resend error: ${result.error.message}`);
    }
    this.log.debug({ to, workspaceName, id: result.data?.id }, 'Resend sendInviteMagicLink ok');
  }

  async sendBetaRequest(submission: BetaRequestSubmission): Promise<void> {
    const subject = `Beta access request — ${submission.name}`;
    const html = betaRequestEmailHtml(submission);
    const text = betaRequestEmailText(submission);

    const result = await this.resend.emails.send({
      from: BETA_REQUEST_FROM,
      to: [...BETA_REQUEST_RECIPIENTS],
      replyTo: submission.email,
      subject,
      html,
      text,
    });

    if (result.error) {
      this.log.error(
        { err: result.error, submitter: submission.email },
        'Resend sendBetaRequest failed',
      );
      throw new Error(`Resend error: ${result.error.message}`);
    }
    this.log.info(
      { submitter: submission.email, id: result.data?.id },
      'Resend sendBetaRequest ok',
    );
  }
}

function signinEmailHtml(link: string): string {
  return `<!doctype html>
<html>
  <body style="font-family: -apple-system, system-ui, sans-serif; padding: 24px;">
    <h2>Sign in to Nugget</h2>
    <p>Click the button below to sign in. This link expires shortly.</p>
    <p><a href="${escapeHtml(link)}" style="display:inline-block;padding:12px 20px;background:#111;color:#fff;border-radius:8px;text-decoration:none;">Sign in</a></p>
    <p style="color:#666;font-size:12px;">If you didn't request this, ignore this email.</p>
  </body>
</html>`;
}

function inviteEmailHtml(link: string, workspaceName: string, inviterName: string): string {
  return `<!doctype html>
<html>
  <body style="font-family: -apple-system, system-ui, sans-serif; padding: 24px;">
    <h2>You've been invited to ${escapeHtml(workspaceName)}</h2>
    <p>${escapeHtml(inviterName)} invited you to join their workspace on Nugget.</p>
    <p><a href="${escapeHtml(link)}" style="display:inline-block;padding:12px 20px;background:#111;color:#fff;border-radius:8px;text-decoration:none;">Accept invite</a></p>
    <p style="color:#666;font-size:12px;">This invite expires in 7 days.</p>
  </body>
</html>`;
}

function betaRequestEmailHtml(s: BetaRequestSubmission): string {
  const buildingBlock = s.building
    ? `<p style="margin-top:18px;"><strong>What they're building / company URL:</strong></p>
       <p style="white-space:pre-wrap;color:#333;">${escapeHtml(s.building)}</p>`
    : '';
  const heardFromBlock = s.heardFrom
    ? `<p style="margin-top:18px;"><strong>How they heard about Nugget:</strong></p>
       <p style="white-space:pre-wrap;color:#333;">${escapeHtml(s.heardFrom)}</p>`
    : '';
  return `<!doctype html>
<html>
  <body style="font-family: -apple-system, system-ui, sans-serif; padding: 24px; color:#111;">
    <h2 style="margin-bottom:4px;">New beta request</h2>
    <p style="color:#666;margin-top:0;">Submitted via nugget.rocks request-access form.</p>
    <p><strong>Name:</strong> ${escapeHtml(s.name)}</p>
    <p><strong>Email:</strong> <a href="mailto:${escapeHtml(s.email)}">${escapeHtml(s.email)}</a></p>
    ${buildingBlock}
    ${heardFromBlock}
    <hr style="margin:24px 0;border:none;border-top:1px solid #eee;">
    <p style="color:#666;font-size:12px;">Reply to this email to respond directly to ${escapeHtml(s.name)}.</p>
  </body>
</html>`;
}

function betaRequestEmailText(s: BetaRequestSubmission): string {
  const lines = [
    'New beta request — submitted via nugget.rocks',
    '',
    `Name:  ${s.name}`,
    `Email: ${s.email}`,
  ];
  if (s.building) {
    lines.push('', "What they're building / company URL:", s.building);
  }
  if (s.heardFrom) {
    lines.push('', 'How they heard about Nugget:', s.heardFrom);
  }
  lines.push('', `Reply to this email to respond directly to ${s.name}.`);
  return lines.join('\n');
}

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export function createMailer(cfg: Config, log: Logger): Mailer {
  if (cfg.RESEND_API_KEY && cfg.RESEND_API_KEY.length > 0) {
    log.info('Using ResendMailer');
    return new ResendMailer(cfg.RESEND_API_KEY, cfg.FROM_EMAIL, log);
  }
  log.warn('RESEND_API_KEY not set — falling back to ConsoleMailer (dev only)');
  return new ConsoleMailer(log);
}
