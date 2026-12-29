import { describe, expect, it } from 'vitest'
import { applyEvidence, declared, suggestions, type Report } from './capabilities'
import { template } from './providers'

describe('deployment matrix', () => {
  const report: Report = {
    requests: 3,
    max_tokens: 128,
    checks: [
      { feature: 'tools', evidence: 'observed', reason: 'call', latency_ms: 11 },
      { feature: 'streaming', evidence: 'accepted', reason: 'field', latency_ms: 8 },
      { feature: 'summary', evidence: 'observed', reason: 'public_summary', latency_ms: 16 },
    ],
  }
  it('only suggests confirmed tools or streaming, never turns on summary', () => {
    const spec = template('compatible')
    spec.model.tools = false
    expect(suggestions(spec, report)).toEqual(['tools'])
    const next = applyEvidence(spec, report)
    expect(next.model.tools).toBe(true)
    expect(spec.model.tools).toBe(false)
    expect(next.options).toEqual(spec.options)
    expect(declared(next, 'summary')).toBe('否')
    expect(declared(next, 'streaming')).toBe('否')
    expect(declared(next, 'effort')).toBe('默认')
  })
  it('a failed request cannot silently remove an existing grant', () => {
    const spec = template('openai')
    expect(
      applyEvidence(spec, {
        ...report,
        checks: [{ feature: 'tools', evidence: 'rejected', latency_ms: 0, reason: 'request' }],
      }),
    ).toEqual(spec)
    spec.model.compat.disable_reasoning_tools = true
    expect(declared(spec, 'reasoning_tools')).toBe('否')
  })
})
