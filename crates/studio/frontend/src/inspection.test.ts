import { describe, expect, it } from 'vitest'
import type { Agent, ToolSpan } from './domain'
import { topology, elapsed, filterCalls, scaleCalls } from './inspection'

function agent(id: number, parent: number | null, role: string): Agent {
  return { id, parent, role, turns: 0, status: 'ready', paused: false }
}
const agents = [
  agent(4, 2, 'Editor'),
  agent(3, 1, 'helper'),
  agent(1, null, 'root'),
  agent(2, 1, 'worker'),
]

describe('team topology', () => {
  it('links by parent even when descendants arrive before their root', () => {
    const [root] = topology(agents, '')
    expect(root.agent.id).toBe(1)
    expect(root.children.map((n) => n.agent.id)).toEqual([2, 3])
    expect(root.children[0].children[0].agent.id).toBe(4)
  })
  it('retains the ancestor chain for role and id searches', () => {
    const [root] = topology(agents, ' EDITOR ')
    expect(root.matched).toBe(false)
    expect(root.children).toHaveLength(1)
    expect(root.children[0].children[0].matched).toBe(true)
    expect(topology(agents, '#4')).toEqual([root])
    expect(topology(agents, 'other')).toEqual([])
  })
  it('preserves an orphan if the parent is not present', () => {
    const [node] = topology(agents.slice(0, 1), '')
    expect(node.agent.parent).toBe(2)
  })
})

function call(
  id: number,
  start: number,
  end: number | null,
  status: ToolSpan['status'] = 'completed',
): ToolSpan {
  return {
    id,
    agent: id,
    name: 'Read',
    kind: 'tool',
    turn: 0,
    round: 1,
    started_ms: start,
    finished_ms: end,
    status,
  }
}

describe('call timeline', () => {
  it('orders chronologically and intersects agent, status, and name filters without mutating the data', () => {
    const calls = [call(2, 20, 50, 'failed'), call(1, 10, 30)]
    expect(filterCalls(calls, null, '', '').map((c) => c.id)).toEqual([1, 2])
    expect(filterCalls(calls, 2, 'failed', ' read ')).toEqual([calls[0]])
    expect(filterCalls(calls, 2, 'completed', '')).toEqual([])
    expect(calls[0].id).toBe(2)
  })
  it('uses one scale for overlapping calls and an advancing clock for pending runs', () => {
    const { extent, rows } = scaleCalls([call(1, 10, 30), call(2, 20, null, 'running')], 50)
    expect(extent).toBe(40)
    expect(rows[0]).toMatchObject({ offset: 0, width: 50, duration: 20 })
    expect(rows[1]).toMatchObject({ offset: 25, width: 75, duration: 30 })
  })
  it('never invents end times for interrupted calls or negative durations', () => {
    const { extent, rows } = scaleCalls([call(1, 11, null, 'interrupted'), call(2, 11, 10)], 90)
    expect(extent).toBe(0)
    expect(rows[0]).toMatchObject({ offset: 0, width: 0, duration: null })
    expect(rows[1].duration).toBe(0)
    expect(elapsed(rows[0].duration)).toBe('耗时未知')
    expect(scaleCalls([], 100)).toEqual({ extent: 0, rows: [] })
  })
})
