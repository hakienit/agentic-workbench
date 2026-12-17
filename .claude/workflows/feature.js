export const meta = {
  name: 'feature',
  description: 'Build an approved Workbench ticket: plan, build by owner, verify, fix blocking findings, report',
  whenToUse: 'After PM approved docs/specs/<ID>.md (Gate 1). Args: { ticket: "WB-001" }',
  phases: [
    { title: 'Plan', detail: 'solution-architect splits spec into tasks by owner' },
    { title: 'Build', detail: 'one engineer per owner, qa-engineer on tests, parallel on disjoint files' },
    { title: 'Verify', detail: 'qa-engineer, security-reviewer, code-reviewer in parallel' },
    { title: 'Fix', detail: 'owners fix blocking findings, two rounds at most' },
  ],
}

const ID = typeof args === 'string' ? args : args && args.ticket
if (!ID) throw new Error('Pass ticket ID, e.g. args = { ticket: "WB-001" }')

const BUILDERS = ['backend-engineer', 'frontend-engineer', 'devops-engineer']
const OWNERS = [...BUILDERS, 'qa-engineer']
const TIER_MODEL = {
  mechanical: { model: 'haiku', effort: 'max' },
  standard: { model: 'sonnet', effort: 'high' },
  critical: { model: 'opus', effort: 'high' },
}
const PLAN = {
  type: 'object',
  required: ['tasks', 'risks', 'securityReview'],
  properties: {
    tasks: {
      type: 'array',
      items: {
        type: 'object',
        required: ['owner', 'title', 'files', 'instructions', 'tier'],
        properties: {
          owner: { type: 'string', enum: OWNERS },
          title: { type: 'string' },
          files: { type: 'array', items: { type: 'string' } },
          instructions: { type: 'string' },
          tier: { type: 'string', enum: Object.keys(TIER_MODEL) },
        },
      },
    },
    contracts: { type: 'string' },
    adrs: { type: 'array', items: { type: 'string' } },
    risks: { type: 'array', items: { type: 'string' } },
    securityReview: { type: 'boolean' },
  },
}
const FINDINGS = {
  type: 'object',
  required: ['summary', 'findings'],
  properties: {
    summary: { type: 'string' },
    findings: {
      type: 'array',
      items: {
        type: 'object',
        required: ['severity', 'file', 'problem', 'fix', 'owner'],
        properties: {
          severity: { type: 'string', enum: ['critical', 'high', 'medium', 'low'] },
          file: { type: 'string' },
          problem: { type: 'string' },
          fix: { type: 'string' },
          owner: { type: 'string', enum: OWNERS },
        },
      },
    },
  },
}
const blocking = (f) => f.severity === 'critical' || f.severity === 'high'

phase('Plan')
const plan = await agent(
  `Ticket ${ID}: plan the build of spec docs/specs/${ID}.md. Split into tasks with one owner each, disjoint files. ` +
    `Engineers write unit tests; qa-engineer writes acceptance and e2e tests. Write API contracts in full under "contracts". ` +
    `Rate each task tier: "mechanical" (config, copy), "standard" (normal feature), "critical" (permissions, secrets, migrations, spawn, isolation). ` +
    `Set securityReview true when touching critical areas, security rules, uploads, CI, deploy; when unsure, true. ` +
    `Reference docs/p0/ and ADRs for design context.`,
  { agentType: 'solution-architect', schema: PLAN, label: 'architect' },
)
if (!plan) throw new Error('No plan: architect did not finish')
log(`${plan.tasks.length} tasks: ` + OWNERS.map((o) => `${o} ${plan.tasks.filter((t) => t.owner === o).length}`).join(', '))

const tasksOf = (owner) => plan.tasks.filter((t) => t.owner === owner)
const brief = (tasks) => tasks.map((t, i) => `${i + 1}. ${t.title}\nFiles: ${t.files.join(', ')}\n${t.instructions}`).join('\n\n')
const TIERS = Object.keys(TIER_MODEL)
const modelFor = (tasks) => TIER_MODEL[TIERS[Math.max(...tasks.map((t) => TIERS.indexOf(t.tier)))]]
const critical = plan.tasks.some((t) => t.tier === 'critical')

phase('Build')
const built = await parallel(
  OWNERS.filter((o) => tasksOf(o).length).map((owner) => () =>
    agent(
      `Ticket ${ID} (spec docs/specs/${ID}.md). Your tasks:\n\n${brief(tasksOf(owner))}\n\nAPI contracts:\n${plan.contracts || 'none'}` +
        (owner === 'qa-engineer' ? `\n\nEngineers are building in parallel: write tests now, do not run gates yet.` : ''),
      { agentType: owner, ...modelFor(tasksOf(owner)), phase: 'Build', label: `${owner} (${modelFor(tasksOf(owner)).model})` },
    ).then((report) => ({ owner, report })),
  ),
)

if (!plan.securityReview) log('security review skipped: architect found no sensitive area')

const verify = (round) =>
  parallel([
    () =>
      agent(
        (round === 1
          ? `Ticket ${ID}, verification round 1. Cover every AC of docs/specs/${ID}.md with tests (the tests you wrote during build count), ` +
            `then run scripts/check.sh (Rust gates, CI checks and, through scripts/check-web.sh, the web gates and Playwright e2e)`
          : `Ticket ${ID}, verification round ${round}, after fixes. Do not write tests: run scripts/check.sh`) +
          `; for a web-only change scripts/check-web.sh alone is enough. Needs the throwaway test Postgres (scripts/pg-test-cluster.sh), never port 5432. ` +
          `If the ticket touched Dockerfile, compose.yaml, ci.yml or scripts/, also run scripts/check-extra.sh workflow-lint and scripts/pipeline-check.sh static. ` +
          `A NOT RUN line (an engine or project that could not run) is reported as not run, never as passed. ` +
          `Report each failing test or gate as a finding (severity high) owned by the engineer whose code must change.`,
        { agentType: 'qa-engineer', ...(round > 1 && TIER_MODEL.mechanical), schema: FINDINGS, phase: 'Verify', label: `qa r${round}` },
      ),
    plan.securityReview && (() =>
      agent(
        `Ticket ${ID}, round ${round}: security review (git diff and new files). Risks named by architect: ${plan.risks.join('; ') || 'none'}. ` +
          `Check docs/p0/08-security-sandbox.md §2 (8-layer model), ADR-0010 (auth, audit), ADR-0015..0018 (binding, relay, PKI, reconnect). ` +
          `Focus on: permission rules per route (CI-08), secrets in logs/responses, input validation, process spawn safety, isolation.`,
        {
          agentType: 'security-reviewer', schema: FINDINGS, phase: 'Verify', label: `security r${round}`,
        })
    ),
    () =>
      agent(
        `Ticket ${ID}, round ${round}: review git diff and new files against docs/specs/${ID}.md for correctness, races, simplicity, test coverage, consistency with P0.`,
        {
          agentType: 'code-reviewer', effort: critical ? 'high' : 'medium', schema: FINDINGS, phase: 'Verify', label: `review r${round}`,
        }),
  ].filter(Boolean)).then((results) => results.filter(Boolean).flatMap((r) => r.findings))

let findings = await verify(1)
let round = 1
while (findings.some(blocking) && round <= 2) {
  phase('Fix')
  const open = findings.filter(blocking)
  log(`round ${round}: ${open.length} blocking findings`)
  await parallel(
    OWNERS.filter((o) => open.some((f) => f.owner === o)).map((owner) => () =>
      agent(
        `Ticket ${ID}: fix these findings in your files, with a test where one is missing:\n\n` +
          open.filter((f) => f.owner === owner).map((f, i) => `${i + 1}. [${f.severity}] ${f.file}: ${f.problem}\nFix: ${f.fix}`).join('\n\n'),
        {
          agentType: owner,
          ...(open.some((f) => f.owner === owner && f.severity === 'critical')
            ? TIER_MODEL.critical
            : { model: 'sonnet', effort: round > 1 ? 'xhigh' : 'high' }),
          phase: 'Fix',
          label: `${owner} fix r${round}`,
        },
      ),
    ),
  )
  findings = await verify(round + 1)
  round += 1
}

const left = findings.filter(blocking)
if (left.length) log(`${left.length} blocking findings left after two fix rounds: EM decides`)
return {
  ticket: ID,
  tasks: plan.tasks.map((t) => `${t.owner}: ${t.title}`),
  adrs: plan.adrs || [],
  risks: plan.risks,
  built: built.filter(Boolean),
  verificationRounds: round,
  blockingLeft: left,
  otherFindings: findings.filter((f) => !blocking(f)),
}
