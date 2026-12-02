import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync, execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const STAGES = ['spotify_read_s', 'search_s', 'local_rank_s', 'add_s'];
const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const BUILD_ROOT = path.join(REPO_ROOT, '.build', 'cargo');
const EVIDENCE_ROOT = path.join(REPO_ROOT, '.nstack', 'evidence');
const MODELED_DELAY_MS = 5;
const EXPECTED = {
  baseline: { sha: 'e6231ab7be92dd4a3e1d65d9a9432926aa0ab05c', version: '0.6.0' },
  candidate: { sha: '861429c5bfa80fdb7b4f474827dd6585a8d6f5fb', version: '0.7.0' },
};
const FLAKE_TEST = 'stale_saved_cookie_is_demoted_and_replaced_by_a_newer_valid_one';
const TEST_ARGV = ['test', '--release', '--locked', '--test', 'bench_070_parity', '--', '--nocapture'];
const PREDICATES = { video_id_ordered: 'video_id equality per ordered fixture row' };
const ALLOW_ENV = new Set([
  'PATH', 'SYSTEMROOT', 'PATHEXT', 'COMSPEC', 'NUMBER_OF_PROCESSORS',
  'PROCESSOR_ARCHITECTURE', 'PROCESSOR_IDENTIFIER', 'CARGO_HOME', 'RUSTUP_HOME',
  'RUSTUP_TOOLCHAIN', 'RUSTFLAGS', 'CARGO_NET_OFFLINE',
]);
const DENY_ENV = /TOKEN|SECRET|PASSWORD|PASSWD|COOKIE|CREDENTIAL|VAULT|AUTH|SP2YT_STATE|SEARCH/i;

const HELP = `bench-070 - honest, deterministic baseline/candidate speed comparison

Exact invocation:
  node scripts/bench-070.mjs --baseline <baseline-checkout> --candidate <candidate-checkout> --trials <n> --condition cold|warm|modeled

Flags:
  --baseline <path>   native checkout to use as the baseline (read-only)
  --candidate <path>  native checkout to use as the candidate (read-only)
  --trials <n>        positive integer; BOTH sides run exactly n trials
  --condition cold    fresh scratch store directory per trial, per side
  --condition warm    one scratch store directory per side, reused across trials
  --condition modeled same as warm, plus a synthetic 5 ms delay per measured search request
                      applied by this harness to the wall time; request counts stay structural,
                      the modeled median and ratio are never live proof
  --self-test         synthetic data only: no network, no credentials, no repo writes
  --help              print this text

Both checkouts are run with the identical argv:
  cargo test --release --locked --test bench_070_parity -- --nocapture
with the identical environment keys and values printed in the JSON result (env_keys,
command.env). Build output is always under:
  ${BUILD_ROOT}/bench-<run>/
The JSON result is also written under:
  ${EVIDENCE_ROOT}/<date>-bench-070-<condition>-<run>/
No Spotify or YouTube Music request is ever made. --live is refused: BUILD owns live proof.
A ratio is reported only when workload and correctness invariants match on both sides:
the same fixtures, inputs and condition, equal trial counts, stable per-side results,
and identical complete quality parity with all four stage timings and wall_s present.
Request counts and pacing are measured outcomes, not dishonesty: batched appends and
bounded concurrency may legitimately change them. Both sides share one request schema:
spotify_read, search, add_items (per-track work), add_batch and read_playlist. When a
read-only checkout's fixture omits a provider counter, that side's add_batch and
read_playlist are derived from its own engine.rs TRANSFER_SLICE and disclosed as such;
no side reports null for a call that exists. Differences go to disclosed_differences
and request_counts_changed / pacing_changed.
Stage lines the test output must emit to be measurable:
  bench fixture <hex>        bench inputs <hex>       bench pacing concurrency=1 delay_ms=0 retries=0
  bench stage spotify_read|search|local_rank|add <seconds>s
  bench request <kind> <count>                       bench identity <predicate> <matched>/<total>
`;

function round(n) { return Math.round(n * 1e6) / 1e6; }
function median(values) {
  const nums = values.filter((v) => typeof v === 'number' && Number.isFinite(v)).sort((a, b) => a - b);
  if (!nums.length) return null;
  const mid = Math.floor(nums.length / 2);
  return nums.length % 2 ? round(nums[mid]) : round((nums[mid - 1] + nums[mid]) / 2);
}
function digest(obj) { return JSON.stringify(obj); }
function uniq(values) { return [...new Set(values)]; }
function fail(message) { process.stderr.write(message + '\n'); process.exit(2); }

function evaluate(baseline, candidate, opts) {
  const reasons = [];
  const disclosed_differences = [];
  if (opts.baseline_condition !== opts.candidate_condition) {
    reasons.push(`condition differs: baseline ${opts.baseline_condition} vs candidate ${opts.candidate_condition}`);
  }
  if (opts.baseline_path === opts.candidate_path) {
    reasons.push('comparison refused: baseline_path equals candidate_path');
  }
  if (baseline.records.length !== candidate.records.length) {
    reasons.push(`trial counts differ: baseline ${baseline.records.length} vs candidate ${candidate.records.length}`);
  }
  if (baseline.records.length !== opts.trials || candidate.records.length !== opts.trials) {
    reasons.push(`trial counts differ: expected ${opts.trials}, baseline ${baseline.records.length}, candidate ${candidate.records.length}`);
  }
  for (const [label, key, word] of [
    ['fixtures', 'fixture_digest', 'fixtures'],
    ['inputs', 'inputs_digest', 'inputs'],
  ]) {
    const b = uniq(baseline.records.map((r) => r[key]));
    const c = uniq(candidate.records.map((r) => r[key]));
    if (b.length !== 1 || c.length !== 1) {
      reasons.push(`${word} differ: unstable ${label} within a side`);
    } else if (b[0] !== c[0]) {
      reasons.push(`${word} differ: baseline ${b[0]} vs candidate ${c[0]}`);
    }
  }
  const baselineRequests = baseline.records[0]?.requests ?? null;
  const candidateRequests = candidate.records[0]?.requests ?? null;
  const request_counts_changed = digest(baselineRequests) !== digest(candidateRequests);
  if (request_counts_changed) {
    disclosed_differences.push(`request counts differ: baseline ${digest(baselineRequests)} vs candidate ${digest(candidateRequests)}`);
  }
  const baselinePacing = baseline.records[0]?.pacing_digest ?? null;
  const candidatePacing = candidate.records[0]?.pacing_digest ?? null;
  const pacing_changed = baselinePacing !== candidatePacing;
  if (pacing_changed) {
    disclosed_differences.push(`pacing differs: baseline ${baselinePacing} vs candidate ${candidatePacing}`);
  }
  const ids = (side) => uniq(side.records.map((r) => digest(r.identity)));
  if (ids(baseline).length !== 1 || ids(candidate).length !== 1 || ids(baseline)[0] !== ids(candidate)[0]) {
    reasons.push('quality parity differs: identity results differ between sides');
  }
  const identity = baseline.records[0]?.identity ?? { predicate: null, matched: 0, total: 0 };
  if (identity.matched !== identity.total) {
    reasons.push(`quality parity incomplete: matched ${identity.matched}/${identity.total}`);
  }
  const missing = [];
  for (const [sideName, side] of [['baseline', baseline], ['candidate', candidate]]) {
    side.records.forEach((r, i) => {
      if (typeof r.exit_code === 'number' && r.exit_code !== 0) {
        reasons.push(`cargo failed: ${sideName} trial ${i + 1} exit ${r.exit_code}`);
      }
      if (r.spawn_error) {
        reasons.push(`cargo spawn failed: ${sideName} trial ${i + 1} ${r.spawn_error}`);
      }
      for (const stage of STAGES) {
        if (typeof r.stages?.[stage] !== 'number' || !Number.isFinite(r.stages[stage])) {
          missing.push(`${sideName} trial ${i + 1} ${stage}`);
        }
      }
      if (typeof r.wall_s !== 'number' || !Number.isFinite(r.wall_s) || r.wall_s <= 0) {
        missing.push(`${sideName} trial ${i + 1} wall_s`);
      }
    });
  }
  if (missing.length) reasons.push(`stage timings unavailable: ${missing.slice(0, 8).join(', ')}`);

  const stageMedians = (side) => Object.fromEntries(
    STAGES.map((stage) => [stage, median(side.records.map((r) => r.stages?.[stage]))]),
  );
  const baselineStage = stageMedians(baseline);
  const candidateStage = stageMedians(candidate);
  const baselineMedian = median(baseline.records.map((r) => r.wall_s));
  const candidateMedian = median(candidate.records.map((r) => r.wall_s));
  const honest = reasons.length === 0;

  return {
    baseline_path: opts.baseline_path,
    candidate_path: opts.candidate_path,
    trials: opts.trials,
    condition: opts.condition ?? opts.baseline_condition,
    per_stage_medians: { baseline: baselineStage, candidate: candidateStage },
    request_counts: {
      baseline: baseline.records[0]?.requests ?? null,
      candidate: candidate.records[0]?.requests ?? null,
    },
    quality_parity: {
      identity_predicate: PREDICATES[identity.predicate] ?? identity.predicate,
      identity_token: identity.predicate,
      matched: identity.matched,
      total: identity.total,
      per_side: { baseline: baseline.records[0]?.identity ?? null, candidate: candidate.records[0]?.identity ?? null },
    },
    output_tail: {
      baseline: baseline.records.find((r) => r.exit_code !== 0)?.output_tail ?? baseline.records.at(-1)?.output_tail ?? null,
      candidate: candidate.records.find((r) => r.exit_code !== 0)?.output_tail ?? candidate.records.at(-1)?.output_tail ?? null,
    },
    medians: { baseline_s: baselineMedian, candidate_s: candidateMedian },
    ratio: honest && candidateMedian > 0 ? round(baselineMedian / candidateMedian) : null,
    honest,
    reasons,
    disclosed_differences,
    request_counts_changed,
    pacing_changed,
    fixtures_digest: baseline.records[0]?.fixture_digest ?? null,
    inputs_digest: baseline.records[0]?.inputs_digest ?? null,
    pacing_digest: baselinePacing,
    pacing_digests: { baseline: baselinePacing, candidate: candidatePacing },
  };
}

function syntheticSide(stages, walls) {
  const fixtures = ['spotify:playlist:37i9dQZF1DXcBWIGoYBM5M', 'rows:25', 'titles:ordered'];
  const requests = { spotify_read: 25, search: 25, add_batch: 25 };
  return {
    records: stages.map((stageSet, i) => ({
      wall_s: walls[i],
      stages: stageSet,
      requests: { ...requests },
      fixture_digest: digest(fixtures),
      inputs_digest: digest({ rows: 25, order: 'as-returned', rate_limit_ms: 0 }),
      pacing_digest: digest({ concurrency: 1, delay_ms: 0, retries: 0 }),
      identity: { predicate: 'video_id_ordered', matched: 25, total: 25 },
    })),
  };
}

function selfTest() {
  const baseline = syntheticSide([
    { spotify_read_s: 1.2, search_s: 12.4, local_rank_s: 0.18, add_s: 0.9 },
    { spotify_read_s: 1.24, search_s: 12.8, local_rank_s: 0.19, add_s: 0.88 },
    { spotify_read_s: 1.22, search_s: 12.6, local_rank_s: 0.17, add_s: 0.92 },
  ], [14.68, 15.11, 14.71]);
  const candidate = syntheticSide([
    { spotify_read_s: 0.95, search_s: 1.3, local_rank_s: 0.16, add_s: 0.4 },
    { spotify_read_s: 0.97, search_s: 1.34, local_rank_s: 0.15, add_s: 0.42 },
    { spotify_read_s: 0.96, search_s: 1.32, local_rank_s: 0.17, add_s: 0.41 },
  ], [2.81, 2.88, 2.86]);
  const opts = {
    baseline_path: '<synthetic>/baseline-checkout',
    candidate_path: '<synthetic>/candidate-checkout',
    trials: 3,
    condition: 'cold',
    baseline_condition: 'cold',
    candidate_condition: 'cold',
  };
  const result = evaluate(baseline, candidate, opts);
  const mutate = (change) => {
    const c = JSON.parse(JSON.stringify(candidate));
    change(c);
    const r = evaluate(baseline, c, opts);
    return { honest: r.honest, ratio: r.ratio, reasons: r.reasons, disclosed_differences: r.disclosed_differences ?? null };
  };
  const honesty_probes = [
    {
      case: 'inputs differ',
      ...mutate((c) => { c.records.forEach((r) => { r.inputs_digest = digest({ rows: 25, order: 'shuffled', rate_limit_ms: 0 }); }); }),
    },
    {
      case: 'pacing differs (disclosed)',
      ...mutate((c) => { c.records.forEach((r) => { r.pacing_digest = digest({ concurrency: 4, delay_ms: 0, retries: 0 }); r.requests.add_batch = 3; }); }),
    },
    {
      case: 'request counts differ only',
      ...mutate((c) => { c.records.forEach((r) => { r.requests = { spotify_read: 25, search: 25, add_batch: 1 }; }); }),
    },
    {
      case: 'fixtures differ',
      ...mutate((c) => { c.records.forEach((r) => { r.fixture_digest = digest(['other-fixture']); }); }),
    },
    {
      case: 'trial counts differ',
      ...mutate((c) => { c.records.pop(); }),
    },
  ];
  process.stdout.write(JSON.stringify({
    ...result,
    schema: 'sp2yt-bench-070/1',
    mode: 'self-test',
    env_keys: [...ALLOW_ENV].sort(),
    command_argv: TEST_ARGV,
    command: { argv: TEST_ARGV, env_keys: [...ALLOW_ENV].sort(), env: { CARGO_NET_OFFLINE: 'true' } },
    honesty_probes,
  }, null, 2) + '\n');
}

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (!['--baseline', '--candidate', '--trials', '--condition'].includes(arg)) fail(`unknown argument: ${arg}`);
    const value = argv[i + 1];
    if (value === undefined) fail(`missing value for ${arg}`);
    out[arg.slice(2)] = value;
    i += 1;
  }
  return out;
}

function scratchEnv(sideRoot, buildDir) {
  const parentHome = process.env.USERPROFILE || process.env.HOME || os.homedir();
  const cargoHome = process.env.CARGO_HOME || path.join(parentHome, '.cargo');
  const rustupHome = process.env.RUSTUP_HOME || path.join(parentHome, '.rustup');
  let toolchain = process.env.RUSTUP_TOOLCHAIN;
  if (!toolchain) {
    try {
      const settings = fs.readFileSync(path.join(rustupHome, 'settings.toml'), 'utf8');
      const m = settings.match(/^\s*default_toolchain\s*=\s*"([^"]+)"/m);
      if (m) toolchain = m[1];
    } catch {}
  }
  const env = {};
  for (const key of Object.keys(process.env)) {
    const upper = key.toUpperCase();
    if (!ALLOW_ENV.has(upper) || DENY_ENV.test(key)) continue;
    env[key] = process.env[key];
  }
  const appdata = path.join(sideRoot, 'appdata');
  const temp = path.join(sideRoot, 'temp');
  const local = path.join(sideRoot, 'localappdata');
  const home = path.join(sideRoot, 'userprofile');
  Object.assign(env, {
    CARGO_HOME: cargoHome,
    RUSTUP_HOME: rustupHome,
    RUSTUP_TOOLCHAIN: toolchain ?? '',
    RUSTFLAGS: process.env.RUSTFLAGS ?? '',
    APPDATA: appdata,
    LOCALAPPDATA: local,
    USERPROFILE: home,
    HOME: home,
    TEMP: temp,
    TMP: temp,
    CARGO_TARGET_DIR: buildDir,
    CARGO_NET_OFFLINE: 'true',
    SP2YT_BENCH: '070',
  });
  return env;
}

function parseBenchOutput(text) {
  const stages = {};
  const requests = {};
  let fixture_digest = null;
  let inputs_digest = null;
  let pacing_digest = null;
  let identity = { predicate: null, matched: 0, total: 0 };
  for (const raw of text.split(/\r?\n/)) {
    const line = raw
      .replace(/\u001B\][^\u0007\u001B]*(?:\u0007|\u001B\\)/g, '')
      .replace(/\u001B\[[0-?]*[ -/]*[@-~]/g, '');
    let m = line.match(/bench\s+stage\s+(spotify_read|search|local_rank|add)\s+([0-9]+(?:\.[0-9]+)?)s/);
    if (m) stages[m[1] + '_s'] = Number(m[2]);
    m = line.match(/bench\s+request\s+([a-z_]+)\s+([0-9]+)/);
    if (m) {
      const key = m[1] === 'add' ? 'add_items' : m[1];
      requests[key] = Number(m[2]);
    }
    m = line.match(/bench\s+fixture\s+([a-f0-9]+)/i);
    if (m) fixture_digest = m[1];
    m = line.match(/bench\s+inputs\s+([a-f0-9]+)/i);
    if (m) inputs_digest = m[1];
    m = line.match(/bench\s+pacing\s+concurrency=([0-9]+)\s+delay_ms=([0-9]+)\s+retries=([0-9]+)/);
    if (m) pacing_digest = digest({ concurrency: Number(m[1]), delay_ms: Number(m[2]), retries: Number(m[3]) });
    m = line.match(/bench\s+identity\s+([a-z_0-9]+)\s+([0-9]+)\/([0-9]+)/);
    if (m) identity = { predicate: m[1], matched: Number(m[2]), total: Number(m[3]) };
  }
  return { stages, requests, fixture_digest, inputs_digest, pacing_digest, identity };
}

function parseFailures(text) {
  const names = new Set();
  for (const raw of text.split(/\r?\n/)) {
    const line = raw
      .replace(/\u001B\][^\u0007\u001B]*(?:\u0007|\u001B\\)/g, '')
      .replace(/\u001B\[[0-?]*[ -/]*[@-~]/g, '');
    const m = line.match(/^\s*test\s+([^\s]+)\s+\.\.\.\s+FAILED/);
    if (m) names.add(m[1]);
  }
  return [...names].sort();
}

function provenance(checkout, label) {
  const want = EXPECTED[label];
  const sha = execFileSync('git', ['-C', checkout, 'rev-parse', 'HEAD'], { encoding: 'utf8', windowsHide: true }).trim();
  const cargo = fs.readFileSync(path.join(checkout, 'native', 'Cargo.toml'), 'utf8');
  const m = cargo.match(/^\s*version\s*=\s*"([^"]+)"/m);
  const version = m ? m[1] : null;
  if (sha !== want.sha) fail(`${label} provenance mismatch: expected SHA ${want.sha}, built ${sha}`);
  if (version !== want.version) fail(`${label} provenance mismatch: expected version ${want.version}, built ${version}`);
  return { sha, version, expected_sha: want.sha, expected_version: want.version, test_binary: null };
}

function deriveAddCounts(checkout, addItems) {
  const source = path.join(checkout, 'native', 'src', 'engine.rs');
  const text = fs.readFileSync(source, 'utf8');
  const m = text.match(/const TRANSFER_SLICE:\s*usize\s*=\s*(\d+)/);
  if (!m) fail(`cannot derive baseline add requests: no TRANSFER_SLICE in ${source}`);
  const slice = Number(m[1]);
  const slices = Math.ceil(addItems / slice);
  return {
    add_batch: 1 + slices,
    read_playlist: 1 + slices + 1,
    derivation: `fixture has no add_batch counter; derived from ${source}: 1 initial progressive add_batch + ceil(${addItems}/${slice})=${slices} proved slices`
  };
}

function unifiedRequests(parsed, checkout) {
  const r = parsed.requests ?? {};
  const addItems = r.add_items ?? 0;
  const derived = r.add_batch == null || r.read_playlist == null
    ? deriveAddCounts(checkout, addItems)
    : null;
  const requests = {
    spotify_read: r.spotify_read ?? 0,
    search: r.search ?? 0,
    add_batch: derived ? derived.add_batch : r.add_batch,
    read_playlist: r.read_playlist ?? (derived ? derived.read_playlist : 0),
  };
  const request_total = Object.values(requests).reduce((a, b) => a + b, 0);
  return { requests, request_total, per_track_work: { add_items: addItems }, request_derivation: derived ? derived.derivation : null };
}

function assertRequestSchema(records) {
  for (const side of ['baseline', 'candidate']) {
    for (const r of records[side]) {
      const v = r.requests;
      const ok = ['spotify_read', 'search', 'add_batch', 'read_playlist']
        .every((key) => Number.isFinite(v[key]) && v[key] > 0);
      if (!ok) fail(`${side} trial ${r.trial}: request counts are null or nonpositive: ${digest(v)}`);
      const sum = Object.values(v).reduce((a, b) => a + b, 0);
      if (sum !== r.request_total) {
        fail(`${side} trial ${r.trial}: split ${sum} does not sum to request total ${r.request_total}`);
      }
    }
  }
}
function runReal(opts) {
  for (const key of ['baseline', 'candidate']) {
    const checkout = path.resolve(opts[key]);
    if (!fs.existsSync(path.join(checkout, 'native', 'Cargo.toml'))) {
      fail(`${key} checkout has no native/Cargo.toml: ${checkout}`);
    }
  }
  const prov = {
    baseline: provenance(path.resolve(opts.baseline), 'baseline'),
    candidate: provenance(path.resolve(opts.candidate), 'candidate'),
  };
  if (!fs.existsSync(BUILD_ROOT)) fs.mkdirSync(BUILD_ROOT, { recursive: true });
  if (!fs.existsSync(EVIDENCE_ROOT)) fs.mkdirSync(EVIDENCE_ROOT, { recursive: true });
  const trials = Number(opts.trials);
  if (!Number.isInteger(trials) || trials < 1) fail('--trials must be a positive integer');
  if (!['cold', 'warm', 'modeled'].includes(opts.condition)) fail('--condition must be cold, warm or modeled');

  const runTag = `${Date.now().toString(36)}-${Math.random().toString(16).slice(2)}`;
  const run = path.join(BUILD_ROOT, `bench-${runTag}`);
  const date = new Date().toISOString().slice(0, 10);
  const evidenceDir = path.join(EVIDENCE_ROOT, `${date}-bench-070-${opts.condition}-${runTag}`);
  const sides = {
    baseline: { checkout: path.resolve(opts.baseline), root: path.join(run, 'baseline'), env: null },
    candidate: { checkout: path.resolve(opts.candidate), root: path.join(run, 'candidate'), env: null },
  };
  try {
    fs.mkdirSync(run, { recursive: true });
    for (const [name, side] of Object.entries(sides)) {
      for (const dir of ['appdata', 'temp', 'localappdata', 'userprofile']) {
        fs.mkdirSync(path.join(side.root, dir), { recursive: true });
      }
      side.env = scratchEnv(side.root, path.join(run, 'target', name));
      const srcCopy = path.join(run, `${name}-src`);
      fs.cpSync(side.checkout, srcCopy, { recursive: true, filter: (entry) => {
        const n = path.basename(entry).toLowerCase();
        return n !== '.git' && n !== 'target' && n !== '.build' && n !== '.worktrees' && n !== '.nstack';
      } });
      fs.mkdirSync(path.join(srcCopy, 'native', 'tests'), { recursive: true });
      fs.copyFileSync(
        path.join(REPO_ROOT, 'native', 'tests', 'bench_070_parity.rs'),
        path.join(srcCopy, 'native', 'tests', 'bench_070_parity.rs'),
      );
      side.cwd = path.join(srcCopy, 'native');
    }
    const records = { baseline: [], candidate: [] };
    for (let trial = 0; trial < trials; trial += 1) {
      const order = trial % 2 === 0 ? ['baseline', 'candidate'] : ['candidate', 'baseline'];
      for (const name of order) {
        const side = sides[name];
        const store = path.join(side.root, 'appdata');
        if (opts.condition === 'cold') {
          fs.rmSync(store, { recursive: true, force: true });
          fs.mkdirSync(store, { recursive: true });
        }
        const cwd = side.cwd;
        const runTrial = () => {
          const start = process.hrtime.bigint();
          const child = spawnSync('cargo', TEST_ARGV, { cwd, env: side.env, encoding: 'utf8', windowsHide: true });
          const measured_wall_s = round(Number(process.hrtime.bigint() - start) / 1e9);
          const output = (child.stdout || '') + (child.stderr || '');
          return { child, measured_wall_s, output, failures: parseFailures(output) };
        };
        let attempt = runTrial();
        process.stderr.write(`bench: trial ${trial + 1}/${trials} ${name} argv=${JSON.stringify(TEST_ARGV)} cwd=${cwd}\n`);
        let flake_retry = null;
        if (attempt.child.status !== 0) {
          const first = { exit_code: attempt.child.status, failures: attempt.failures, output_tail: attempt.output.slice(-1500) };
          const test = first.failures[0] ?? '<unknown>';
          process.stderr.write(`bench: retry ${name} trial ${trial + 1} ${test}\n`);
          const retry = runTrial();
          flake_retry = {
            side: name,
            trial: trial + 1,
            test,
            first,
            retry: { exit_code: retry.child.status, failures: retry.failures, output_tail: retry.output.slice(-1500) },
            accepted: retry.child.status === 0 && retry.failures.length === 0,
          };
          attempt = retry;
        }
        const parsed = parseBenchOutput(attempt.output);
        const unified = unifiedRequests(parsed, side.checkout);
        const model_s = opts.condition === 'modeled'
          ? round(((parsed.requests?.search ?? 0) * MODELED_DELAY_MS) / 1000)
          : 0;
        const wall_s = round(attempt.measured_wall_s + model_s);
        records[name].push({
          trial: trial + 1,
          wall_s,
          measured_wall_s: attempt.measured_wall_s,
          model_s,
          stages: parsed.stages,
          requests: unified.requests,
          request_total: unified.request_total,
          request_derivation: unified.request_derivation,
          per_track_work: unified.per_track_work,
          fixture_digest: parsed.fixture_digest,
          inputs_digest: parsed.inputs_digest,
          pacing_digest: parsed.pacing_digest,
          identity: parsed.identity,
          exit_code: attempt.child.status,
          spawn_error: attempt.child.error?.message ?? null,
          failures: attempt.failures,
          flake_retry,
          output_tail: attempt.output.slice(-1500),
        });

      }
    }
    const flake_retries = [...records.baseline, ...records.candidate]
      .filter((r) => r.flake_retry !== null)
      .map((r) => r.flake_retry);
    for (const name of ['baseline', 'candidate']) {
      const deps = path.join(run, 'target', name, 'deps');
      const exe = fs.existsSync(deps)
        ? fs.readdirSync(deps).find((f) => /^bench_070_parity-.*\.exe$/.test(f))
        : null;
      prov[name].test_binary = exe ? path.join(deps, exe) : null;
    }
    assertRequestSchema(records);
    const result = evaluate(
      { records: records.baseline },
      { records: records.candidate },
      {
        baseline_path: path.resolve(opts.baseline),
        candidate_path: path.resolve(opts.candidate),
        trials,
        condition: opts.condition,
        baseline_condition: opts.condition,
        candidate_condition: opts.condition,
      },
    );
    const failureSides = new Map();
    for (const fr of flake_retries) {
      if (!failureSides.has(fr.test)) failureSides.set(fr.test, new Set());
      failureSides.get(fr.test).add(fr.side);
    }
    const oneSided = [...failureSides.entries()].filter(([, s]) => s.size < 2).map(([t]) => t);
    if (oneSided.length) {
      result.honest = false;
      result.ratio = null;
      result.reasons.push(...oneSided.map((t) => `one-sided failure: ${t}`));
    }
    const body = {
      ...result,
      schema: 'sp2yt-bench-070/1',
      mode: 'real',
      env_keys: Object.keys(sides.baseline.env).sort(),
      command_argv: TEST_ARGV,
      command: { argv: TEST_ARGV, env_keys: Object.keys(sides.baseline.env).sort(), env: sides.baseline.env },
      command_env_by_side: { baseline: sides.baseline.env, candidate: sides.candidate.env },
      build_root: run,
      provenance: prov,
      request_totals: {
        baseline: { total: records.baseline[0].request_total, split: records.baseline[0].requests, derivation: records.baseline[0].request_derivation },
        candidate: { total: records.candidate[0].request_total, split: records.candidate[0].requests, derivation: records.candidate[0].request_derivation },
      },
      trial_records: records,
      flake_retries,
      latency_model: opts.condition === 'modeled' ? {
        injected_delay_ms: MODELED_DELAY_MS,
        applies_to: 'each measured search request, added to wall time by this harness after each trial',
        formula: 'modeled_wall_s = measured_wall_s + 5ms * search_requests / 1000',
        live_measurement: false,
        disclosure: 'Synthetic delay computed by the harness, not a network call and not a live measurement. Both sides use the same formula on their own measured search request counts. Request counts remain the structural metric; the modeled median and ratio are not live proof.'
      } : null,
      cleanup: 'removed build root after run',
    };
    fs.mkdirSync(evidenceDir, { recursive: true });
    const evidenceFile = path.join(evidenceDir, 'result.json');
    fs.writeFileSync(evidenceFile, JSON.stringify({ ...body, evidence_file: evidenceFile }, null, 2) + '\n');
    fs.rmSync(run, { recursive: true, force: true });
    process.stdout.write(JSON.stringify({ ...body, evidence_file: evidenceFile }, null, 2) + '\n');
  } catch (err) {
    try { fs.rmSync(run, { recursive: true, force: true }); } catch {}
    fail(`bench aborted: ${err.message}`);
  }
}

const argv = process.argv.slice(2);
if (argv.includes('--live') || argv.some((a) => /--ignored|live_parity/i.test(a))) {
  fail('BUILD owns live proof');
}
if (argv.includes('--help')) {
  process.stdout.write(HELP);
} else if (argv.includes('--self-test')) {
  selfTest();
} else {
  runReal(parseArgs(argv));
}
