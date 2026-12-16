import { describe, expect, test } from "bun:test";
import { runInNewContext } from "node:vm";
import {
  ProtocolError,
  type DriverWorld,
  type SystemReply,
  appJson,
  encodeDriverReply,
  encodeDriverRequest,
  encodeSystemReply,
  encodeSystemRequest,
} from "../../src/system/protocol.ts";

/** The encoding every frame used before the fast path: one stringify with the bigint replacer. */
function naive(value: unknown): string {
  return JSON.stringify(value, (_key, v: unknown) => {
    if (typeof v === "bigint") throw new ProtocolError("a bigint inside an app value can't be sent as JSON; convert it first");
    return v;
  });
}

type Outcome = { text: string | undefined } | { error: string; message: string };

function outcome(encode: (value: unknown) => string, value: unknown): Outcome {
  try {
    return { text: encode(value) };
  } catch (e) {
    return { error: (e as Error).constructor.name, message: (e as Error).message };
  }
}

/** mulberry32: a small seeded generator, so a failing case names its seed. */
function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const raw = (json: string): unknown => (JSON as unknown as { rawJSON(text: string): unknown }).rawJSON(json);
const wave = "hello\u{1F44B}";
const strings = ["", "a", wave, wave.slice(0, 6), "\uDC4B", "\\ud83d", 'q"uote', "line\nbreak", "\u0000", " ", "é"];
const keys = ["a", "b", "", "toJSON", "__proto__", "0", wave, wave.slice(0, 6), "k\"ey"];

/** Any value an app might put in a frame, including the ones JSON refuses or drops. */
function gen(next: () => number, depth: number): unknown {
  const pick = <T>(xs: readonly T[]): T => xs[Math.floor(next() * xs.length)]!;
  const leaves: (() => unknown)[] = [
    () => null,
    () => undefined,
    () => next() < 0.5,
    () => pick([0, -0, 1, -1.5, 2 ** 53 + 2, 1e21, Number.NaN, Infinity, -Infinity, Number.MAX_VALUE]),
    () => pick(strings),
    () => pick([0n, 1n, -(2n ** 70n)]),
    () => Object(pick([1n, 0n])),
    () => new String(pick(strings)),
    () => new Number(pick([1, Number.NaN])),
    () => new Boolean(false),
    () => new Date(Math.floor(next() * 1e12)),
    () => new Date(Number.NaN),
    () => Symbol("s"),
    () => () => 1,
    () => raw(pick(['"x"', "1", "null", '"\\ud83d"'])),
    () => runInNewContext("new String('realm')"),
    () => new Map([[1, 2]]),
    () => new Uint8Array([1, 2]),
  ];
  if (depth <= 0 || next() < 0.35) return pick(leaves)();
  const child = () => gen(next, depth - 1);
  const containers: (() => unknown)[] = [
    () => Array.from({ length: Math.floor(next() * 4) }, child),
    () => {
      const holes: unknown[] = [];
      holes[2] = child();
      return holes;
    },
    () => Object.fromEntries(Array.from({ length: Math.floor(next() * 4) }, () => [pick(keys), child()])),
    () => {
      const v = child();
      return { toJSON: () => v };
    },
    () => {
      const v = child();
      return { toJSON: (key: string) => ({ key, v }) };
    },
    () => ({ [Symbol("hidden")]: child(), shown: child() }),
    () => {
      const o: Record<string, unknown> = { before: child() };
      Object.defineProperty(o, "boom", { enumerable: true, get: () => { throw new RangeError("getter threw"); } });
      return o;
    },
    () => {
      const o: Record<string, unknown> = { a: child() };
      o["self"] = o;
      return o;
    },
    () => Object.assign(Object.create({ inherited: 1n }), { own: child() }),
  ];
  return pick(containers)();
}

describe("appJson gives JSON.stringify-with-the-bigint-replacer's exact text or error", () => {
  test("for 20,000 generated app values", () => {
    for (let seed = 1; seed <= 20_000; seed++) {
      const value = gen(rng(seed), 4);
      const want = outcome(naive, value);
      const got = outcome(appJson, value);
      if (JSON.stringify(got) !== JSON.stringify(want)) {
        throw new Error(`seed ${seed}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
      }
    }
  });

  test("the generator reaches every outcome the comparison depends on", () => {
    // A fixture guard: if the generator stopped producing these, the comparison above would pass vacuously.
    const seen = new Set<string>();
    for (let seed = 1; seed <= 20_000; seed++) {
      const got = outcome(naive, gen(rng(seed), 4));
      if ("text" in got) seen.add((got.text ?? "").includes("\\ud83d") ? "text with an escaped surrogate" : "text");
      else seen.add(`${got.error}: ${got.message.slice(0, 30)}`);
    }
    expect([...seen].sort()).toEqual(
      expect.arrayContaining([
        "text",
        "text with an escaped surrogate",
        "ProtocolError: a bigint inside an app value c",
        "RangeError: getter threw",
        expect.stringMatching(/^TypeError: /), // a cycle, or a boxed bigint the replacer can't see
      ]),
    );
  });

  test("a bigint's own toJSON runs before the check, in both", () => {
    const proto = BigInt.prototype as unknown as { toJSON?: () => string };
    proto.toJSON = function () {
      return `${this}n`;
    };
    try {
      for (const value of [1n, { n: 2n }, [3n, Object(4n)]]) {
        expect(outcome(appJson, value)).toEqual(outcome(naive, value));
      }
      expect(appJson({ n: 2n })).toBe('{"n":"2n"}');
    } finally {
      delete proto.toJSON;
    }
  });
});

describe("every frame encoder still refuses a bigint, and half a character, as before", () => {
  const cut = wave.slice(0, 6);
  const reply = (state: unknown): SystemReply => ({
    id: 1,
    ok: true,
    result: null,
    idle: true,
    out: [],
    nextTimerNs: null,
    timers: {},
    events: [],
    done: [],
    decisions: { platform: { decisions: [], forced: 0 }, runtime: { decisions: [], forced: 0 } },
    nodes: [],
    state,
  });
  const world: DriverWorld = { step: 1, snapshots: {}, calls: [], events: [], deliveries: [], nowNs: 0n };
  const encoders: [string, (app: unknown) => string][] = [
    ["system request", (app) => encodeSystemRequest(1, { op: "act", node: "a", nowNs: 1n, action: app, schedules: {} })],
    ["system reply", (app) => encodeSystemReply(reply(app))],
    ["driver request", (app) => encodeDriverRequest(1, { op: "act", world, actions: [app] })],
    ["driver reply", (app) => encodeDriverReply({ id: 1, ok: true, result: app })],
  ];

  for (const [name, encode] of encoders) {
    test(name, () => {
      expect(() => encode({ n: 1n })).toThrow(new ProtocolError("a bigint inside an app value can't be sent as JSON; convert it first"));
      // The bigint check runs while encoding, the half-character check on the line after it: the bigint is named first.
      expect(() => encode({ label: cut, n: 1n })).toThrow(/bigint inside an app value/);
      expect(() => encode({ label: cut })).toThrow(/holds half a character \(a lone surrogate\)/);
      expect(encode({ label: wave, gone: undefined, at: { toJSON: () => "now" } })).toContain(`{"label":"${wave}","at":"now"}`);
    });
  }
});
