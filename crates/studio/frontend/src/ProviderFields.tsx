import {
  protocolNames,
  protocols,
  providerNames,
  template,
  type Protocol,
  type Provider,
  type Spec,
} from './providers'

type Props = { spec: Spec; change: (spec: Spec, resetKey?: boolean) => void; locked: boolean }

export function ProviderFields({ spec, change, locked }: Props) {
  const { model, options } = spec
  const { provider } = model.compat
  const patch = (fields: Partial<Spec['model']>, opts?: Partial<Spec['options']>) =>
    change(
      { ...spec, model: { ...model, ...fields }, options: { ...options, ...opts } },
      'endpoint' in fields,
    )
  const compat = (fields: Partial<Spec['model']['compat']>) =>
    patch({ compat: { ...model.compat, ...fields } })
  const set = (opts: Partial<Spec['options']>) => patch({}, opts)
  const replace = (provider: Provider, wire?: Protocol) =>
    change({ ...template(provider, wire), name: spec.name }, true)
  const chat = model.protocol === 'chat' && provider !== 'deepseek'
  const responses = model.protocol === 'responses' && provider !== 'deepseek'
  return (
    <fieldset disabled={locked} className="provider-fields">
      <div className="field-grid">
        <label>
          提供商
          <select value={provider} onChange={(e) => replace(e.target.value as Provider)}>
            {Object.entries(providerNames).map(([id, name]) => (
              <option key={id} value={id}>
                {name}
              </option>
            ))}
          </select>
        </label>
        <label>
          协议
          <select value={model.protocol} onChange={(e) => replace(provider, e.target.value as Protocol)}>
            {protocols[provider].map((id) => (
              <option key={id} value={id}>
                {protocolNames[id]}
              </option>
            ))}
          </select>
        </label>
        <label>
          配置名称
          <input
            value={spec.name}
            maxLength={80}
            placeholder="例：研发组主模型"
            onChange={(e) => change({ ...spec, name: e.target.value })}
          />
        </label>
        <label>
          模型 ID
          <input
            value={model.model}
            spellCheck={false}
            placeholder="输入服务端的模型名"
            onChange={(e) => patch({ model: e.target.value })}
          />
        </label>
      </div>
      <label>
        服务地址
        <input
          value={model.endpoint}
          spellCheck={false}
          type="url"
          placeholder="完整请求 URL，含接口路径"
          onChange={(e) => patch({ endpoint: e.target.value })}
        />
      </label>
      {!locked && <small>请核对完整 URL，凭据只填在下方。修改地址或切换协议会清空密钥。</small>}
      <div className="feature-list">
        <label>
          <input
            type="checkbox"
            checked={options.stream}
            onChange={(e) => patch({ streaming: e.target.checked }, { stream: e.target.checked })}
          />{' '}
          流式输出
        </label>
        <label>
          <input
            type="checkbox"
            checked={model.tools}
            onChange={(e) => patch({ tools: e.target.checked })}
          />{' '}
          支持工具调用
        </label>
        {responses && (
          <label>
            <input
              type="checkbox"
              checked={options.search}
              onChange={(e) =>
                patch({ web_search: e.target.checked }, { search: e.target.checked, retries: 0 })
              }
            />{' '}
            联网搜索
          </label>
        )}
      </div>
      <details>
        <summary>推理、输出与兼容性</summary>
        <div className="field-grid">
          <label>
            推理强度
            <input
              list="efforts"
              value={options.effort || ''}
              placeholder="服务默认"
              onChange={(e) => set({ effort: e.target.value || null })}
            />
            <datalist id="efforts">
              {(model.reasoning.length
                ? model.reasoning
                : ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max']
              ).map((v) => (
                <option value={v} key={v} />
              ))}
            </datalist>
          </label>
          <label>
            最大输出 tokens
            <input
              value={options.max_tokens ?? ''}
              type="number"
              min={1}
              step={1}
              placeholder="4096"
              onChange={(e) => set({ max_tokens: e.target.value ? Number(e.target.value) : null })}
            />
          </label>
          <label>
            限流重试次数
            <select
              disabled={options.search}
              value={options.retries}
              onChange={(e) => set({ retries: Number(e.target.value) })}
            >
              {[0, 1, 2, 3].map((n) => (
                <option key={n} value={n}>
                  {n}
                </option>
              ))}
            </select>
          </label>
        </div>
        <small>请按模型能力填写强度。联网搜索会禁用重试，可能产生额外费用。</small>
        <div className="feature-list">
          {chat && (
            <>
              <label>
                <input
                  type="checkbox"
                  checked={model.developer}
                  onChange={(e) => patch({ developer: e.target.checked })}
                />{' '}
                developer 角色
              </label>
              <label>
                <input
                  type="checkbox"
                  checked={model.compat.legacy_tokens}
                  onChange={(e) => compat({ legacy_tokens: e.target.checked })}
                />{' '}
                使用 max_tokens
              </label>
            </>
          )}
          {responses && (
            <label>
              <input
                type="checkbox"
                checked={model.continuation}
                onChange={(e) => patch({ continuation: e.target.checked })}
              />{' '}
              允许服务端存储响应
            </label>
          )}
          <label>
            <input
              type="checkbox"
              checked={model.compat.disable_reasoning_tools}
              onChange={(e) => compat({ disable_reasoning_tools: e.target.checked })}
            />{' '}
            禁止推理与工具并用
          </label>
        </div>
      </details>
    </fieldset>
  )
}
