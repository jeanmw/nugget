import { describe, it, expect } from 'vitest';
import { compareSemver } from '../services/min_version.service.js';

/**
 * These cases MUST stay in lockstep with `semver_less`'s tests in
 * apps/desktop/src-tauri/src/backend/mod.rs — the desktop decides whether to
 * show the update prompt and this decides what the dashboard/logs believe, so
 * a divergence means the two disagree about who is below the floor.
 */

const lt = (a: string, b: string): boolean => compareSemver(a, b) < 0;

describe('compareSemver', () => {
  it('orders the numeric core', () => {
    expect(lt('0.1.0', '0.2.0')).toBe(true);
    expect(lt('0.1.0', '0.1.1')).toBe(true);
    expect(lt('0.2.0', '0.1.9')).toBe(false);
    expect(compareSemver('1.0.0', '1.0.0')).toBe(0);
  });

  it('ranks a release above its pre-releases', () => {
    expect(lt('1.0.0-rc.1', '1.0.0')).toBe(true);
    expect(lt('1.0.0', '1.0.0-rc.1')).toBe(false);
    expect(lt('1.0.0-alpha', '1.0.0-beta')).toBe(true);
  });

  // Numeric pre-release identifiers compare NUMERICALLY (semver §11.4.1).
  // A plain string compare ranked "beta.9" above "beta.20" ('9' > '2'), so a
  // floor of beta.20 silently failed to gate every single-digit beta from 3 up.
  it('compares numeric pre-release identifiers numerically', () => {
    expect(lt('0.2.0-beta.9', '0.2.0-beta.20')).toBe(true);
    expect(lt('0.2.0-beta.20', '0.2.0-beta.9')).toBe(false);
    expect(lt('0.2.0-beta.2', '0.2.0-beta.10')).toBe(true);
    expect(lt('0.2.0-beta.3', '0.2.0-beta.20')).toBe(true);
    expect(lt('1.0.0-rc.2', '1.0.0-rc.10')).toBe(true);
    expect(lt('1.0.0-rc.10', '1.0.0-rc.2')).toBe(false);
  });

  it('handles the post-beta 1.x line', () => {
    expect(lt('0.2.0-beta.20', '1.0.0')).toBe(true);
    expect(lt('0.2.0-beta.20', '1.0.0-rc.1')).toBe(true);
    expect(lt('1.0.0-rc.10', '1.0.0')).toBe(true);
    expect(lt('1.0.0', '1.0.1')).toBe(true);
    expect(lt('1.0.0', '1.1.0')).toBe(true);
    expect(lt('1.0.0', '0.9.9')).toBe(false);
  });

  // §11.4.2-4: numeric identifiers rank below alphanumeric ones, and a longer
  // identifier set outranks the prefix it extends.
  it('handles mixed identifier kinds', () => {
    expect(lt('1.0.0-1', '1.0.0-alpha')).toBe(true);
    expect(lt('1.0.0-alpha', '1.0.0-1')).toBe(false);
    expect(lt('1.0.0-alpha', '1.0.0-alpha.1')).toBe(true);
    expect(lt('1.0.0-alpha.1', '1.0.0-alpha')).toBe(false);
    expect(lt('1.0.0-alpha.beta', '1.0.0-beta')).toBe(true);
  });

  // §10: build metadata is ignored for precedence.
  it('ignores build metadata', () => {
    expect(compareSemver('1.0.0+build.1', '1.0.0+build.2')).toBe(0);
    expect(lt('1.0.0+build.9', '1.0.1')).toBe(true);
    expect(lt('1.0.0-rc.1+build.5', '1.0.0')).toBe(true);
  });
});
