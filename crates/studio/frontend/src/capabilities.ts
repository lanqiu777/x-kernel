import type { Spec } from './providers'

export const labels = {
  text: '普通回复',
  streaming: '流式回复',
  tools: '工具调用',
  json_schema: '结构化输出',
  developer: 'developer 角色',
  effort: '推理档位',
  summary: '公开摘要',
  reasoning_tools: '推理与工具并用',
  web_search: '联网搜索',
  continuation: '服务端续接',
}
export const evidence = {
  observed: '已观测',
  accepted: '已接受',
  rejected: '请求被拒',
  unknown: '未确认',
  skipped: '未测试',
}

export const reasons: Record<string, string> = {
  stopped: '前序失败或超时，停止后续请求',
  configuration: '本地预检未通过',
  wire: '当前适配器不提供此功能',
  privacy: '不主动开启存储或付费搜索',
  select_effort: '请选择推理档位后再测',
  disabled: '当前设置已关闭此项',
  request: '服务拒绝该请求组合，可能有其他限制',
  answer: '返回有效文本',
  sse: '收到正文事件和结束标志',
  call: '仅返回指定的测试调用，参数正确',
  no_valid_call: '未返回符合要求的工具调用',
  public_summary: '返回公开推理内容',
  schema_match: '输出匹配测试结构',
  field: '服务接受该字段，也可能忽略',
  no_evidence: '未观察到期望的行为',
  authentication: '检查密钥和模型权限',
  quota: '检查账户额度',
  rate_limit: '服务限流',
  endpoint: '检查模型名和接口地址或稍后再试',
  transport: '连接失败，请检查地址和网络',
  invalid_response: '响应不完整或不符合协议',
  timeout: '请求超时',
}

type Feature = keyof typeof labels
export type Check = {
  feature: Feature
  evidence: keyof typeof evidence
  reason: string
  latency_ms: number | null
}
export type Report = { requests: number; max_tokens: number; checks: Check[] }

export function declared({ model, options }: Spec, feature: Feature) {
  const flag = {
    text: true,
    streaming: model.streaming,
    tools: model.tools,
    json_schema: model.compat.json_schema,
    developer: model.developer,
    effort: options.effort !== null,
    summary: options.reasoning_summary,
    reasoning_tools: model.tools && !model.compat.disable_reasoning_tools,
    web_search: model.web_search,
    continuation: model.continuation,
  }[feature]
  if (feature === 'effort') return options.effort || '默认'
  return flag ? '是' : '否'
}

// Deliberately narrow. A single rejection does not justify disabling a capability,
// and a probe must never grant a session access to actual tools on its own.
export function suggestions(spec: Spec, report: Report) {
  const observed = new Set(report.checks.filter((c) => c.evidence === 'observed').map((c) => c.feature))
  return (['streaming', 'tools'] as const).filter((f) => observed.has(f) && !spec.model[f])
}

export function applyEvidence(spec: Spec, report: Report): Spec {
  const changes = suggestions(spec, report)
  return {
    ...spec,
    model: {
      ...spec.model,
      tools: spec.model.tools || changes.includes('tools'),
      streaming: spec.model.streaming || changes.includes('streaming'),
    },
    options: { ...spec.options, stream: spec.options.stream || changes.includes('streaming') },
  }
}
