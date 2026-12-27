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
    }
  }
  options: {
    stream: boolean
    search: boolean
    effort: string | null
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
    options: { ...options, effort },
  }
}
