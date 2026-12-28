import { canSummarize, effortLevels, reasoningOptions, type Spec } from './providers'

type Props = {
  spec: Spec
  set: (opts: Partial<Spec['options']>) => void
}

export function ReasoningFields({ spec, set }: Props) {
  const { model, options } = spec
  const effort = options.effort
  const mode = effort === 'none' ? 'disabled' : effort != null ? 'enabled' : 'default'
  const supported = canSummarize(model, effort)
  const choices = effortLevels(model)
  const fixedBudget = model.protocol === 'gemini' && /gemini-3/i.test(model.model)
  const custom = effort && mode === 'enabled' && !choices.includes(effort)
  const update = (next: string | null) => set(reasoningOptions(spec, next))

  return (
    <div className="reasoning-fields">
      <div className="field-grid">
        <label>
          推理模式
          <select
            value={mode}
            onChange={({ target }) =>
              update(
                target.value === 'default' ? null : target.value === 'disabled' ? 'none' : choices[0],
              )
            }
          >
            <option value="default">跟随服务默认值</option>
            <option value="enabled">开启推理</option>
            <option value="disabled" disabled={fixedBudget}>
              关闭推理
            </option>
          </select>
        </label>
        {mode === 'enabled' && (
          <label>
            推理强度
            <input list="efforts" value={effort || ''} onChange={(e) => update(e.target.value)} />
            <datalist id="efforts">
              {[...choices, ...(custom ? [effort] : [])].map((v) => (
                <option value={v} key={v} />
              ))}
            </datalist>
          </label>
        )}
      </div>
      <div className="feature-list">
        <label>
          <input
            type="checkbox"
            disabled={!supported}
            checked={supported && !!options.reasoning_summary}
            onChange={(e) => set({ reasoning_summary: e.target.checked })}
          />
          显示推理摘要
        </label>
        <small>
          {supported
            ? '仅展示服务返回的公开内容，按会话保存在本地。'
            : mode === 'disabled'
              ? '请先开启推理。'
              : model.protocol === 'messages'
                ? '请先选择开启推理并设置强度。'
                : '当前协议不提供公开摘要。'}
        </small>
      </div>
      {fixedBudget && <small>此模型可选择较低强度，无关闭选项。</small>}
      {mode !== 'default' && <small>仅适用于支持此设置的部署。请用「测试连接」核对模型能力。</small>}
    </div>
  )
}
