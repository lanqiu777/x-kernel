import type { ToolMode } from './toolModes'
export const labels = {
  ready: '就绪',
  running: '运行中',
  waiting: '等待消息',
  joining: '等待子任务',
  paused: '已暂停',
  offline: '待恢复',
  done: '已完成',
  failed: '失败',
  cancelled: '已取消',
}
export type Status = keyof typeof labels
export type ToolSpan = {
  id: number
  agent: number
  turn: number
  round: number
  name: string
  kind: 'tool' | 'team' | 'skill'
  status: 'running' | 'completed' | 'failed' | 'interrupted' | 'submitted'
  started_ms: number
  finished_ms: number | null
}
export type Binding = { provider: string; workspace: string; tool_mode?: ToolMode }
export type Summary = {
  tool_mode?: ToolMode
  lead?: string | null
  workspace?: string
  provider?: string
  model?: string
  pending?: number
  branch?: { name: string; parent: string; answer: number } | null
  id: string
  title: string
  updated: number
  status: Status
}
export type Agent = {
  id: number
  parent: number | null
  role: string
  status: Status
  paused: boolean
  turns: number
}
export type Detail = Summary & {
  fork_points?: number[]
  agents: Agent[]
  messages: { role: 'user' | 'assistant'; text: string }[]
  tokens: number
  error: string | null
}
export type Trace = { seq: number; agent: number; turn: number; event: string; time: number }
export type Page = { name: string; body: string }
export type Command =
  | { action: 'send'; agent: number; text: string }
  | { action: 'pause' | 'resume' | 'cancel'; agent: number }
  | { action: 'restore' }

export function terminal(status: Status) {
  return status === 'done' || status === 'failed' || status === 'cancelled'
}

export function recipients(detail?: Detail) {
  if (!detail || terminal(detail.status) || detail.status === 'offline') return []
  return detail.agents.filter((a) => !terminal(a.status))
}

export function matches(sessions: Summary[], search: string) {
  const value = search.trim().toLowerCase()
  return sessions.filter((s) => s.title.toLowerCase().includes(value))
}

export function groupDate(seconds: number, now = new Date()) {
  const midnight = new Date(now.getFullYear(), now.getMonth(), now.getDate())
  if (seconds * 1000 >= midnight.getTime()) return '今天'
  midnight.setDate(midnight.getDate() - 1)
  return seconds * 1000 >= midnight.getTime() ? '昨天' : '更早'
}

export const repository = 'https://github.com/lanqiu777/x-kernel'
export function wikiTarget(href: string, pages: Page[]) {
  const page = pages.find((p) => p.name + '.md' === href)
  if (page) return { page: page.name }
  const url = new URL(href, repository + '/blob/main/docs/wiki/')
  return { url: url.href }
}
