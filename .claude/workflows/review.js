export const meta = {
  name: 'review',
  description: 'Review a Workbench branch: security, correctness, test coverage in parallel, each finding verified by a skeptic',
  whenToUse: 'Before merge or release. Args: { base: "main" } (default main); reviews base...HEAD plus uncommitted work',
  phases: [
    { title: 'Review', detail: 'security-reviewer, code-reviewer, qa-engineer (coverage)' },
    { title: 'Verify', detail: 'a second reviewer tries to refute each medium-or-worse finding' },
  ],
}

const BASE = (args && args.base) || 'main'
const SCOPE = `the changes in git diff ${BASE}...HEAD plus uncommitted work`
const FINDINGS = {
  type: 'object',
  required: ['findings'],
  properties: {
    findings: {
      type: 'array',
      items: {
        type: 'object',
        required: ['severity', 'file', 'problem', 'scenario', 'fix'],
        properties: {
          severity: { type: 'string', enum: ['critical', 'high', 'medium', 'low'] },
          file: { type: 'string' },
          problem: { type: 'string' },
          scenario: { type: 'string' },
          fix: { type: 'string' },
        },
      },
    },
  },
}
const VERDICT = {
  type: 'object',
  required: ['real', 'reason'],
  properties: { real: { type: 'boolean' }, reason: { type: 'string' } },
}
const LENSES = [
  {
    agentType: 'security-reviewer',
    prompt:
      `Security review of ${SCOPE}. Per docs/p0/08-security-sandbox.md §2 (8-layer model), check: ` +
      `(1) every route has auth rule per CI-08; (2) policy snapshot immutable; (3) audit trail per ADR-0010; ` +
      `(4) secrets never in logs/responses/DB (ADR-0011); (5) input validation at trust boundaries; ` +
      `(6) process spawn safety (ADR-0009); (7) sandbox rules (ADR-0003); (8) subagent containment per G-13; ` +
      `(9) message binding to node+fence per ADR-0015; (10) CI/deploy per ADR-0001.`,
  },
  {
    agentType: 'code-reviewer',
    prompt:
      `Correctness and simplicity review of ${SCOPE}. Per docs/p0/02 §3, check: ` +
      `(1) change respects crate boundary matrix; (2) single-writer table rule; (3) immutable decision logic in wb-domain; ` +
      `(4) fences and leases guard replay; (5) outbox durability; (6) no abstraction with one implementation; ` +
      `(7) new tests fail without the change; (8) naming and conventions consistent.`,
  },
  {
    agentType: 'qa-engineer',
    prompt:
      `Do not write tests. List behaviour in ${SCOPE} that no test covers, as findings (what could break unnoticed). ` +
      `Check: AC from docs/specs/ covered? Edge cases in AC? Refuse paths (401 login-required, 403 forbidden, 404 not found)?`,
  },
]

phase('Review')
const results = await pipeline(
  LENSES,
  (lens) => agent(
    lens.prompt,
    {
      agentType: lens.agentType,
      effort: lens.agentType === 'qa-engineer' ? 'xhigh' : 'high',
      schema: FINDINGS,
      phase: 'Review',
      label: lens.agentType,
    },
  ),
  (found, lens) =>
    parallel(
      (found ? found.findings : []).map((f) => () =>
        f.severity === 'low'
          ? Promise.resolve({ ...f, lens: lens.agentType, verdict: { real: true, reason: 'low severity, not verified' } })
          : agent(
              `Try to refute this finding about ${SCOPE}. Read the code. Default to real=false if it does not hold.\n` +
                `[${f.severity}] ${f.file}: ${f.problem}\nScenario: ${f.scenario}`,
              {
                agentType: lens.agentType === 'security-reviewer' ? 'code-reviewer' : 'security-reviewer',
                effort: 'high',
                schema: VERDICT,
                phase: 'Verify',
                label: `verify ${f.file}`,
              },
            ).then((verdict) => ({ ...f, lens: lens.agentType, verdict })),
      ),
    ),
)

const order = { critical: 0, high: 1, medium: 2, low: 3 }
const all = results.filter(Boolean).flat().filter(Boolean)
const confirmed = all.filter((f) => f.verdict && f.verdict.real).sort((a, b) => order[a.severity] - order[b.severity])
log(`${confirmed.length} of ${all.length} findings confirmed`)
return { base: BASE, confirmed, refuted: all.filter((f) => !f.verdict || !f.verdict.real).map((f) => `${f.file}: ${f.problem}`) }
