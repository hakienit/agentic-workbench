export const meta = {
  name: 'bugfix',
  description: 'Fix a Workbench bug: reproduce with a failing test, fix in the owning area, verify',
  whenToUse: 'For a bug ticket (WB-NNN with type:bug). Args: { ticket: "WB-013" }',
  phases: [
    { title: 'Reproduce', detail: 'qa-engineer writes a test that fails because of the bug' },
    { title: 'Fix', detail: 'the owning engineer makes it pass without weakening it' },
    { title: 'Verify', detail: 'gates and code review' },
  ],
}

const ID = typeof args === 'string' ? args : args && args.ticket
if (!ID) throw new Error('Pass ticket ID, e.g. args = { ticket: "WB-013" }')

const OWNERS = ['backend-engineer', 'frontend-engineer', 'devops-engineer']
const REPRO = {
  type: 'object',
  required: ['reproduced', 'analysis'],
  properties: {
    reproduced: { type: 'boolean' },
    test: { type: 'string', description: 'file and test name that fails now' },
    owner: { type: 'string', enum: OWNERS },
    analysis: { type: 'string', description: 'root cause as far as known, with file:line' },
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
        required: ['severity', 'file', 'problem', 'fix'],
        properties: {
          severity: { type: 'string', enum: ['critical', 'high', 'medium', 'low'] },
          file: { type: 'string' },
          problem: { type: 'string' },
          fix: { type: 'string' },
        },
      },
    },
  },
}

phase('Reproduce')
const repro = await agent(
  `Bug ticket ${ID}. Write the smallest automated test that fails because of this bug, run it to show it fails, ` +
    `and name the engineer who owns the code at fault (see .claude/agents/ and .claude/README.md). ` +
    `Test can be: Rust unit test, integration test, Playwright e2e, or domain logic test in wb-domain. ` +
    `Reference docs/specs/${ID}.md if it exists.`,
  { agentType: 'qa-engineer', effort: 'xhigh', schema: REPRO, label: 'reproduce' },
)
if (!repro || !repro.reproduced) return { ticket: ID, reproduced: false, analysis: repro ? repro.analysis : 'qa-engineer did not finish' }

phase('Fix')
const fix = await agent(
  `Bug ticket ${ID}. The failing test ${repro.test} shows it. Analysis: ${repro.analysis}\n` +
    `Fix the root cause in shared code (check every caller per docs/p0/02 §4). Keep the test unchanged, run your package tests (cargo test --package <crate>).`,
  { agentType: repro.owner || 'backend-engineer', effort: 'xhigh', label: 'fix' },
)

phase('Verify')
const [gates, review] = await parallel([
  () => agent(
    `Bug ticket ${ID}: run ${repro.test}, then scripts/check.sh (it includes scripts/check-web.sh and the Playwright e2e; never port 5432). ` +
      `A NOT RUN line is reported as not run, never as passed. Report failures as findings.`,
    { agentType: 'qa-engineer', model: 'haiku', effort: 'max', schema: FINDINGS, phase: 'Verify', label: 'gates' },
  ),
  () => agent(
    `Bug ticket ${ID}: review git diff for the fix. Is the root cause fixed? Are other callers safe? ` +
      `Is the test meaningful? Per docs/p0/02 §4 (single-writer tables) and ADR-0005 (idempotent retry).`,
    {
      agentType: 'code-reviewer', schema: FINDINGS, phase: 'Verify', label: 'review',
    },
  ),
])
return { ticket: ID, test: repro.test, analysis: repro.analysis, fix, gates, review }
