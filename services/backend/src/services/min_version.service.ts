import type { DB } from '../db/index.js';

export interface MinVersionRecord {
  value: string;
  updatedAt: number;
}

export interface MinVersionService {
  /// The lowest desktop version the proxy will accept. The desktop
  /// sends `X-Discovery-Version` on every proxy call; the proxy returns
  /// 426 Upgrade Required for any version below this floor.
  get(): MinVersionRecord;
  set(value: string): MinVersionRecord;
}

interface Row {
  value: string;
  updated_at: number;
}

export function createMinVersionService(db: DB): MinVersionService {
  return {
    get() {
      const row = db
        .prepare<[], Row>(`SELECT value, updated_at FROM min_version WHERE k = 'min'`)
        .get();
      if (!row) {
        // Seeded by migration 0005, but be defensive — first call on a
        // never-migrated DB still returns a sane default rather than
        // throwing through the proxy.
        return { value: '0.0.0', updatedAt: 0 };
      }
      return { value: row.value, updatedAt: row.updated_at };
    },

    set(value) {
      const trimmed = value.trim();
      if (!/^\d+\.\d+\.\d+(-[\w.]+)?$/.test(trimmed)) {
        throw new Error(`min_version must be semver-shaped (got "${value}")`);
      }
      const now = Date.now();
      db.prepare(
        `INSERT INTO min_version (k, value, updated_at)
         VALUES ('min', ?, ?)
         ON CONFLICT(k) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at`,
      ).run(trimmed, now);
      return { value: trimmed, updatedAt: now };
    },
  };
}

/// Compare two semver-ish strings the way the proxy needs to decide
/// "is the desktop version below the floor?" Returns -1, 0, 1. Pre-
/// release suffixes (`-beta.1`, `-rc.2`) are compared lexicographically
/// after the numeric parts; `1.2.3` is treated as newer than `1.2.3-x`,
/// matching semver's `1.2.3 > 1.2.3-anything` rule.
export function compareSemver(a: string, b: string): number {
  const parse = (s: string): { nums: number[]; pre: string | null } => {
    const [head, pre] = s.split('-', 2);
    const nums = (head ?? '0').split('.').map((p) => Number.parseInt(p, 10) || 0);
    while (nums.length < 3) nums.push(0);
    return { nums, pre: pre ?? null };
  };
  const A = parse(a);
  const B = parse(b);
  for (let i = 0; i < 3; i += 1) {
    const aNum = A.nums[i] ?? 0;
    const bNum = B.nums[i] ?? 0;
    if (aNum !== bNum) return aNum < bNum ? -1 : 1;
  }
  // Release > pre-release (semver §11).
  if (A.pre === null && B.pre !== null) return 1;
  if (A.pre !== null && B.pre === null) return -1;
  if (A.pre === null && B.pre === null) return 0;
  if ((A.pre ?? '') < (B.pre ?? '')) return -1;
  if ((A.pre ?? '') > (B.pre ?? '')) return 1;
  return 0;
}
