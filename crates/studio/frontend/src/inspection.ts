import type { Agent, ToolSpan } from './domain'

export type Member = { agent: Agent; children: Member[]; matched: boolean }

// Scan by id first so a child may arrive before its parent. Filtering keeps the
// ancestor path, including retired parents, rather than reparenting matches.
export function topology(agents: Agent[], query: string): Member[] {
  const search = query.toLowerCase().trim()
  const byId = new Map(agents.map((a) => [a.id, a]))
  const nodes = new Map<number, Member>()
  const roots: Member[] = []
  for (const agent of agents) {
    if (!`${agent.role} #${agent.id}`.toLowerCase().includes(search)) continue
    let cursor: Agent | undefined = agent
    while (cursor && !nodes.has(cursor.id)) {
      nodes.set(cursor.id, { agent: cursor, children: [], matched: false })
      cursor = cursor.parent === null ? undefined : byId.get(cursor.parent)
    }
    nodes.get(agent.id)!.matched = true
  }
  for (const node of [...nodes.values()].sort((a, b) => a.agent.id - b.agent.id)) {
    const parent = node.agent.parent === null ? undefined : nodes.get(node.agent.parent)
    if (parent) parent.children.push(node)
    else roots.push(node)
  }
  return roots
}

export const callStatus = {
  running: '进行中',
  completed: '完成',
  failed: '失败',
  interrupted: '中断',
  submitted: '已提交',
} satisfies Record<ToolSpan['status'], string>

export function filterCalls(calls: ToolSpan[], agent: number | null, status: string, search: string) {
  const needle = search.toLowerCase().trim()
  return calls
    .filter(
      (call) =>
        (agent === null || call.agent === agent) &&
        (!status || call.status === status) &&
        call.name.toLowerCase().includes(needle),
    )
    .sort((a, b) => a.started_ms - b.started_ms || a.id - b.id)
}

// Use one clock and one scale for overlapping calls. A call interrupted by
// process exit may have no known end; show only its start, never an invented duration.
export function scaleCalls(calls: ToolSpan[], now: number) {
  let start = Infinity
  let end = -Infinity
  const rows = calls.map((call) => {
    const finish = call.finished_ms ?? (call.status === 'running' ? now : null)
    const duration = finish === null ? null : Math.max(0, finish - call.started_ms)
    start = Math.min(start, call.started_ms)
    end = Math.max(end, call.started_ms + (duration ?? 0))
    return { call, duration }
  })
  const extent = Math.max(0, end - start)
  const percent = 100 / Math.max(1, extent)
  return {
    extent,
    rows: rows.map((row) => ({
      ...row,
      offset: (row.call.started_ms - start) * percent,
      width: (row.duration ?? 0) * percent,
    })),
  }
}

export function elapsed(ms: number | null) {
  if (ms === null) return '耗时未知'
  if (ms < 1000) return ms + ' ms'
  if (ms < 60000) return (ms / 1000).toFixed(2) + ' s'
  return Math.floor(ms / 60000) + ' 分 ' + Math.floor((ms % 60000) / 1000) + ' 秒'
}
