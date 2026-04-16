import { Resend } from 'resend';
import type { Logger } from '../logger.js';
import type { Config } from '../config.js';

export type MagicLinkPurpose = 'signin' | 'invite';

export interface Mailer {
  sendMagicLink(to: string, link: string, purpose: MagicLinkPurpose): Promise<void>;
  sendInviteMagicLink(
    to: string,
    link: string,
    workspaceName: string,
    inviterName: string,
  ): Promise<void>;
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
      purpose === 'signin' ? 'Sign in to Discovery' : 'Your Discovery link';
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
    const subject = `${inviterName} invited you to ${workspaceName} on Discovery`;
    const html = inviteEmailHtml(link, workspaceName, inviterName);
    const text = `${inviterName} invited you to join ${workspaceName} on Discovery.\n\nAccept: ${link}`;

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
}

function signinEmailHtml(link: string): string {
  return `<!doctype html>
<html>
  <body style="font-family: -apple-system, system-ui, sans-serif; padding: 24px;">
    <h2>Sign in to Discovery</h2>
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
    <p>${escapeHtml(inviterName)} invited you to join their workspace on Discovery.</p>
    <p><a href="${escapeHtml(link)}" style="display:inline-block;padding:12px 20px;background:#111;color:#fff;border-radius:8px;text-decoration:none;">Accept invite</a></p>
    <p style="color:#666;font-size:12px;">This invite expires in 7 days.</p>
  </body>
</html>`;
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
