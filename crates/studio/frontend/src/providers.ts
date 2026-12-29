export const protocolNames = {
  chat: 'Chat Completions',
  responses: 'Responses',
  messages: 'Messages',
  gemini: 'Gemini',
}

export const providerNames = {
  deepseek: 'DeepSeek',
  openai: 'OpenAI',
  anthropic: 'Anthropic',
  google: 'Google',
  compatible: '兼容服务 / 本地',
}

export type Provider = keyof typeof providerNames
export type Protocol = keyof typeof protocolNames
export const protocols: Record<Provider, Protocol[]> = {
  deepseek: ['chat', 'responses'],
  openai: ['responses', 'chat'],
  anthropic: ['messages'],
  google: ['gemini'],
  compatible: ['chat', 'responses', 'messages', 'gemini'],
}

export type Spec = {
  name: string
  model: {
    model: string
    endpoint: string
    protocol: Protocol
    tools: boolean
    streaming: boolean
    developer: boolean
    continuation: boolean
    web_search: boolean
    reasoning: string[]
    compat: {
      provider: Provider
      legacy_tokens: boolean
      disable_reasoning_tools: boolean
      json_schema?: boolean
    }
  }
  options: {
    stream: boolean
    search: boolean
    effort: string | null
    reasoning_summary?: boolean
    max_tokens: number | null
    retries: number
  }
}
export type Preset = Spec & { id: string; ready: boolean; requires_key: boolean }
export type Catalog = { providers: Preset[] }

function endpoint(provider: Provider, protocol: Protocol) {
  switch (provider) {
    case 'google':
      return 'https://generativelanguage.googleapis.com/v1beta/models/{model}:{method}'
    case 'anthropic':
      return 'https://api.anthropic.com/v1/messages'
    case 'deepseek':
      return protocol === 'chat' ? 'https://api.deepseek.com/chat/completions' : ''
    case 'openai':
      return 'https://api.openai.com/v1/' + (protocol === 'chat' ? 'chat/completions' : 'responses')
    case 'compatible':
      return ''
  }
}

// A protocol or vendor change is a fresh deployment, not a partial update. In
// particular no auth state, continuation, search, or developer flag carries over.
export function template(provider: Provider, protocol = protocols[provider][0]): Spec {
  const deepseek = provider === 'deepseek'
  const stream = provider !== 'compatible'
  return {
    name: '',
    model: {
      model: deepseek ? 'deepseek-flash' : '',
      protocol,
      endpoint: endpoint(provider, protocol),
      tools: true,
      streaming: stream,
      continuation: false,
      developer: false,
      web_search: false,
      reasoning: deepseek ? ['none', 'low', 'high', 'max'] : [],
      compat: { provider, legacy_tokens: deepseek, disable_reasoning_tools: false },
    },
    options: {
      stream,
      search: false,
      effort: deepseek && protocol === 'chat' ? 'none' : null,
      max_tokens: null,
      retries: 0,
    },
  }
}

export function duplicate({ name, model, options }: Preset): Spec {
  return { name: name.slice(0, 74) + ' · 副本', model, options }
}

export function normalize(spec: Spec): Spec {
  const { model, options } = spec
  const effort = options.effort?.trim() || null
  const reasoning =
    effort && !model.reasoning.includes(effort) ? [...model.reasoning, effort] : model.reasoning
  return {
    name: spec.name.trim(),
    model: { ...model, endpoint: model.endpoint.trim(), model: model.model.trim(), reasoning },
    options: reasoningOptions(spec, effort),
  }
}

export function canSummarize(model: Spec['model'], effort: string | null) {
  if (effort === 'none') return false
  switch (model.protocol) {
    case 'chat':
      return model.compat.provider === 'deepseek'
    case 'messages':
      return Boolean(effort)
    case 'responses':
    case 'gemini':
      return true
  }
}

// Clearing the reasoning mode must not leave a hidden request for a summary.
export function reasoningOptions(spec: Spec, effort: string | null): Spec['options'] {
  return {
    ...spec.options,
    effort,
    reasoning_summary: Boolean(spec.options.reasoning_summary && canSummarize(spec.model, effort)),
  }
}

export function effortLevels(model: Spec['model']) {
  if (model.compat.provider === 'deepseek') return ['high', 'low', 'max']
  if (model.protocol === 'messages') return ['high', 'medium', 'low', 'max']
  if (model.protocol === 'gemini') return ['high', 'medium', 'low', 'minimal']
  return ['medium', 'low', 'minimal', 'high', 'xhigh']
}
