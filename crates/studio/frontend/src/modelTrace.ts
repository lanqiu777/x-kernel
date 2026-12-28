/** Public, redacted data only. Durations and usage can be unknown on older runs. */
export type ModelCall = {
  trace_id: string
  span_id: string
  agent: number
  turn: number
  round: number
  model: string
  provider: string
  protocol: string
  stream: boolean
  effort: string | null
  search: boolean
  tools: string[]
  started_ms: number
  finished_ms: number | null
  first_token_ms: number | null
  status: 'running' | 'completed' | 'failed' | 'interrupted'
  error: string | null
  usage: {
    input: number | null
    output: number | null
    total: number | null
    reasoning: number | null
    cached_input: number | null
  }
  summary: string | null
}

export function recentCalls(calls: ModelCall[], agent: number | null, status = '', search = '') {
  const needle = search.trim().toLowerCase()
  return calls
    .filter(
      (call) =>
        (agent === null || call.agent === agent) &&
        (!status || call.status === status) &&
        (!needle ||
          [call.model, call.provider, call.protocol, call.trace_id, call.span_id, ...call.tools].some(
            (field) => field.toLowerCase().includes(needle),
          )),
    )
    .sort((a, b) => b.started_ms - a.started_ms || b.turn - a.turn || b.round - a.round)
}

export function totalTokens(call: ModelCall) {
  const { total, input, output } = call.usage
  // Reasoning and cached tokens are subsets, not additional charges.
  return total ?? (input != null && output != null ? input + output : null)
}

export function duration(call: ModelCall, now: number) {
  const stop = call.finished_ms ?? (call.status === 'running' ? now : null)
  return stop === null ? null : Math.max(0, stop - call.started_ms)
}

export function metrics(rows: ModelCall[]) {
  const reported = rows.map(totalTokens).filter((n) => n != null)
  const latency = rows.map((row) => row.first_token_ms).filter((n) => n != null)
  const sum = (values: number[]) => values.reduce((a, b) => a + b, 0)
  return {
    tokens: reported.length ? sum(reported) : null,
    measured: reported.length,
    latency: latency.length ? Math.round(sum(latency) / latency.length) : null,
    failures: rows.filter((row) => row.status === 'failed' || row.status === 'interrupted').length,
  }
}

export function toolHint(row: ModelCall, mode?: string) {
  if (row.tools.length) return '模型自行决定是否调用已提供的工具。'
  if (mode === 'off') return '已关闭会话工具。新建会话时可选基础工具或团队工具。'
  if (row.agent !== 1) return '此成员本轮没有工具授权，请检查角色权限。'
  if (mode === 'auto') return '自动模式未启用工具，请检查模型是否声明支持工具调用。'
  if (mode === 'profile') return '启动配置没有提供工具，请检查工具授权、团队与技能设置。'
  return '本轮没有提供本地工具，请检查模型能力与会话授权。'
}
