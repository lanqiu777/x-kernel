import { Wrench } from 'lucide-react'
import type { Spec } from './providers'
import { accessPlan, modeLabels, type ToolMode, type ToolSetup } from './toolModes'

type Props = {
  mode: ToolMode
  change: (mode: ToolMode) => void
  setup: ToolSetup
  disabled: boolean
  config?: Spec
}

export function ToolAccess({ mode, change, setup, disabled, config }: Props) {
  const plan = accessPlan(setup, mode, config)
  return (
    <div className="tool-access">
      <label>
        <Wrench />
        <select
          aria-label="会话工具"
          value={plan.mode}
          disabled={disabled || setup.tool_modes.length === 1}
          onChange={(e) => change(e.target.value as ToolMode)}
        >
          {setup.tool_modes.map((item) => (
            <option key={item} value={item}>
              {modeLabels[item]}
            </option>
          ))}
        </select>
      </label>
      <div aria-live="polite">
        {plan.tools.length && !plan.conflict ? (
          <details>
            <summary>
              {plan.tools.length} 项 · {plan.hint}
            </summary>
            <div className="tool-tags">
              {plan.tools.map((name) => (
                <code key={name}>{name}</code>
              ))}
            </div>
          </details>
        ) : (
          <small className={plan.conflict ? 'access-error' : undefined}>{plan.hint}</small>
        )}
        {plan.search && <small>另启用模型服务的联网搜索。</small>}
      </div>
    </div>
  )
}
