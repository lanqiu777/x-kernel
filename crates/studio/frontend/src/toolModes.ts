import type { Spec } from './providers'

export const modeLabels = {
  auto: '自动工具',
  basic: '基础工具',
  team: '团队工具',
  review: '逐次审批',
  off: '关闭工具',
  profile: '启动配置',
}
export type ToolMode = keyof typeof modeLabels
export type ToolSetup = {
  tool_modes: ToolMode[]
  profile_tools: string[]
  profile_tool_capable: boolean
  session_tools?: boolean
}

const basic = ['current_time', 'calculate']
const team = [
  'spawn',
  'delegate',
  'send_message',
  'list_agents',
  'inspect_agent',
  'wait',
  'join',
  'cancel_agent',
]
const exchange = ['session_contacts', 'session_send']

// Preview only. The actual request in mtrace is authoritative after launch.
export function accessPlan(setup: ToolSetup, requested: ToolMode, config?: Spec) {
  const capable = config?.model.tools ?? setup.profile_tool_capable
  const effort = config?.options.effort
  const incompatible = config?.model.compat.disable_reasoning_tools && effort && effort !== 'none'
  const mode = setup.tool_modes.includes(requested) ? requested : setup.tool_modes[0]
  const choice = mode === 'auto' ? (capable && !incompatible ? 'basic' : 'off') : mode
  const proposed =
    choice === 'basic'
      ? basic
      : choice === 'review'
        ? [...basic, 'text_read', 'text_write', 'run_command']
        : choice === 'team'
          ? [...basic, ...team]
          : choice === 'profile'
            ? setup.profile_tools
            : []
  const names = new Set(proposed)
  if (setup.session_tools && choice !== 'off' && capable) exchange.forEach((tool) => names.add(tool))
  const tools = [...names]
  const conflict =
    !capable && tools.length
      ? '当前模型未声明工具调用能力，请选择其他模型或关闭工具。'
      : tools.length && incompatible
        ? '当前配置禁止推理与工具并用，请切换模型配置或关闭工具。'
        : ''
  const hint =
    conflict ||
    (choice === 'off'
      ? mode === 'auto'
        ? '模型或推理配置不支持工具，自动模式将关闭工具和联网搜索。'
        : '本会话不提供工具和联网搜索。'
      : choice === 'profile'
        ? tools.length
          ? '工具由启动配置授予，成员权限可能不同。'
          : '当前启动配置没有授予本地工具。'
        : choice === 'review'
          ? '读写文本与固定命令逐次审批。基础工具直接可用。'
          : choice === 'team'
            ? '可计算、查询时间，并委派任务或协调团队成员。'
            : '可计算和查询时间。')
  return { mode, tools, conflict, hint, search: choice !== 'off' && !!config?.options.search }
}
