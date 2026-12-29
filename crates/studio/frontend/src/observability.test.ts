import { describe, expect, it } from 'vitest'
import {
  budgetSummary,
  usd,
  duration,
  metrics,
  recentCalls,
  toolHint,
  totalTokens,
  type ModelCall,
} from './modelTrace'
import { canSummarize, normalize, reasoningOptions, template } from './providers'
import { accessPlan, type ToolSetup } from './toolModes'

const setup: ToolSetup = {
  tool_modes: ['auto', 'basic', 'team', 'off'],
  profile_tool_capable: true,
  profile_tools: [],
}

describe('session grants', () => {
  it('previews automatic and explicit grants from the selected deployment', () => {
    const spec = template('openai')
    expect(accessPlan(setup, 'auto', spec).tools).toEqual(['current_time', 'calculate'])
    expect(accessPlan(setup, 'team', spec).tools).toContain('delegate')
    spec.model.tools = false
    expect(accessPlan(setup, 'auto', spec)).toMatchObject({ tools: [], conflict: '' })
    expect(accessPlan(setup, 'team', spec).conflict).toBeTruthy()
  })
  it('respects the profile and user opt-out, even with cross-session tools enabled', () => {
    const fixed: ToolSetup = {
      ...setup,
      tool_modes: ['profile'],
      profile_tools: ['custom'],
      session_tools: true,
    }
    expect(accessPlan(fixed, 'team')).toMatchObject({
      mode: 'profile',
      tools: ['custom', 'session_contacts', 'session_send'],
    })
    expect(fixed.profile_tools).toEqual(['custom'])
    expect(accessPlan({ ...setup, session_tools: true }, 'off').tools).toEqual([])
  })
  it('warns about incompatible reasoning and tool declarations', () => {
    const spec = template('deepseek')
    spec.model.compat.disable_reasoning_tools = true
    expect(accessPlan(setup, 'basic', spec).conflict).toBe('')
    spec.options.effort = 'high'
    spec.options.search = true
    expect(accessPlan(setup, 'auto', spec)).toMatchObject({ tools: [], conflict: '', search: false })
    expect(accessPlan(setup, 'off', spec).search).toBe(false)
    expect(accessPlan(setup, 'basic', spec).conflict).toBeTruthy()
    expect(accessPlan(setup, 'off', spec).conflict).toBe('')
  })
})

describe('provider summaries', () => {
  it('requires explicit opt-in and clears stale options when unavailable', () => {
    const spec = template('deepseek')
    expect(reasoningOptions(spec, 'high').reasoning_summary).toBe(false)
    spec.options.reasoning_summary = true
    expect(reasoningOptions(spec, 'high').reasoning_summary).toBe(true)
    expect(normalize(spec).options.reasoning_summary).toBe(false)
    expect(spec.options.reasoning_summary).toBe(true)
  })
  it('checks provider, protocol, and effort together', () => {
    expect(canSummarize(template('openai', 'chat').model, 'high')).toBe(false)
    expect(canSummarize(template('compatible').model, 'high')).toBe(false)
    expect(canSummarize(template('openai').model, null)).toBe(true)
    expect(canSummarize(template('google').model, 'none')).toBe(false)
    expect(canSummarize(template('anthropic').model, null)).toBe(false)
    expect(canSummarize(template('anthropic').model, 'high')).toBe(true)
  })
})

const call: ModelCall = {
  trace_id: 'abcd',
  span_id: 'f123',
  agent: 1,
  turn: 0,
  round: 0,
  model: 'model',
  provider: 'example',
  protocol: 'chat',
  stream: true,
  effort: null,
  search: false,
  tools: ['calculate'],
  started_ms: 100,
  finished_ms: 125,
  first_token_ms: 0,
  status: 'completed',
  error: null,
  usage: { input: 15, output: 5, total: null, reasoning: 4, cached_input: 10 },
  summary: null,
}
describe('model trace', () => {
  it('uses reported totals first and never double-counts cached or reasoning tokens', () => {
    expect(totalTokens(call)).toBe(20)
    expect(totalTokens({ ...call, usage: { ...call.usage, total: 0 } })).toBe(0)
    const failed: ModelCall = {
      ...call,
      status: 'failed',
      usage: { ...call.usage, output: null },
      first_token_ms: null,
    }
    expect(metrics([call, failed])).toEqual({ tokens: 20, measured: 1, latency: 0, failures: 1 })
    expect(metrics([failed])).toMatchObject({ tokens: null, latency: null })
  })
  it('computes live durations without extrapolating interrupted calls', () => {
    expect(duration(call, 200)).toBe(25)
    expect(duration({ ...call, finished_ms: null, status: 'running' }, 200)).toBe(100)
    expect(duration({ ...call, finished_ms: null, status: 'interrupted' }, 200)).toBeNull()
  })
  it('keeps search scoped to public metadata and supports member and state filters', () => {
    const rows: ModelCall[] = [
      call,
      { ...call, status: 'running', agent: 2, started_ms: 110, tools: [], summary: 'private' },
    ]
    expect(recentCalls(rows, null)[0]).toBe(rows[1])
    expect(recentCalls(rows, 1, 'completed', ' ABCD ')).toEqual([call])
    expect(recentCalls(rows, null, '', 'CALC')).toEqual([call])
    expect(recentCalls(rows, null, '', 'private')).toEqual([])
    expect(toolHint(rows[1], 'team')).toContain('成员')
    expect(toolHint(rows[1], 'off')).toContain('已关闭')
  })
})

describe('session budget', () => {
  it('distinguishes zero-cost calls from unknown prices and incomplete counters', () => {
    expect(usd(0)).toBe('$0.000000')
    expect(usd(15)).toBe('$0.000015')
    expect(usd(12345678)).toBe('$12.345678')
    expect(usd(null)).toBe('—')
    expect(usd(Number.MAX_SAFE_INTEGER + 1)).toBe('—')
    expect(budgetSummary([call])).toMatchObject({ priced: 0, cost: null })
    expect(budgetSummary([{ ...call, cost_microusd: 0 }])).toMatchObject({ priced: 1, cost: 0 })
  })
  it('aggregates all members before filtering and reports last dispatch limits', () => {
    const calls = [
      { ...call, cost_microusd: 15, session_token_limit: 50 },
      call,
      {
        ...call,
        agent: 2,
        cost_microusd: 17,
        session_token_limit: 100,
        session_cost_limit_microusd: 200,
      },
    ]
    expect(budgetSummary(calls)).toEqual({
      priced: 2,
      cost: 32,
      tokens: 60,
      tokenLimit: 100,
      costLimit: 200,
    })
  })
})
