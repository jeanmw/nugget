import { describe, it, expect } from 'vitest';
import { normalizeRuleIds } from '../routes/modes.js';

interface RuleLike {
  id?: unknown;
  family?: string;
  trigger?: string;
}

const rule = (id: unknown, family = 'pin-to-past'): RuleLike => ({ id, family, trigger: 't' });

describe('normalizeRuleIds', () => {
  it('passes valid unique ids through untouched (same object references)', () => {
    const input = [rule('VC-01'), rule('VC-02', 'test-the-signal')];
    const { rules, fixed } = normalizeRuleIds(input);
    expect(fixed).toBe(0);
    expect(rules[0]).toBe(input[0]);
    expect(rules[1]).toBe(input[1]);
  });

  it('uppercases and trims recoverable ids', () => {
    const { rules, fixed } = normalizeRuleIds([rule(' vc-01 ')]);
    expect(fixed).toBe(1);
    expect((rules[0] as RuleLike).id).toBe('VC-01');
  });

  it('replaces duplicate ids with a family-prefixed id', () => {
    const { rules, fixed } = normalizeRuleIds([rule('VC-01'), rule('VC-01')]);
    expect(fixed).toBe(1);
    expect((rules[0] as RuleLike).id).toBe('VC-01');
    expect((rules[1] as RuleLike).id).toBe('PP-01');
  });

  it('synthesizes ids for missing or malformed ones', () => {
    const { rules, fixed } = normalizeRuleIds([
      rule(undefined, 'stop-and-redirect'),
      rule('this is not an id', 're-anchor'),
      rule(42, 'unknown-family'),
    ]);
    expect(fixed).toBe(3);
    expect((rules[0] as RuleLike).id).toBe('SR-01');
    expect((rules[1] as RuleLike).id).toBe('RA-01');
    expect((rules[2] as RuleLike).id).toBe('R-01');
  });

  it('avoids colliding with ids already taken when synthesizing', () => {
    const { rules } = normalizeRuleIds([rule('PP-01'), rule(null), rule(null)]);
    expect((rules[1] as RuleLike).id).toBe('PP-02');
    expect((rules[2] as RuleLike).id).toBe('PP-03');
  });

  it('leaves non-object entries alone', () => {
    const input: unknown[] = ['garbage', rule('VC-09')];
    const { rules, fixed } = normalizeRuleIds(input);
    expect(fixed).toBe(0);
    expect(rules[0]).toBe('garbage');
  });

  it('rejects long variant-style ids that defeat debounce keying', () => {
    const { rules, fixed } = normalizeRuleIds([rule('VC-09 variant — vision without mechanism')]);
    expect(fixed).toBe(1);
    expect((rules[0] as RuleLike).id).toBe('PP-01');
  });
});
