import { createServer } from 'node:http'
import { createHash, randomBytes } from 'node:crypto'
import { pathToFileURL } from 'node:url'

const nonce = () => randomBytes(32).toString('base64url')
const hash = value => createHash('sha256').update(value).digest('base64url')
const valid = value => /^[A-Za-z0-9_-]{43}$/.test(value ?? '')

// One short-lived map per process. No passwords, persisted grants or refresh tokens.
export function broker({ origin, client, secret, request = fetch, clock = Date.now }) {
  if (new URL(origin).origin !== origin || !origin.startsWith('https://') || !client || !secret) throw Error('OAuth configuration missing')
  const pending = new Map()
  const redirect = origin + '/callback'
  return createServer(async (req, res) => {
    res.setHeader('Cache-Control', 'no-store')
    res.setHeader('Referrer-Policy', 'no-referrer')
    res.setHeader('Content-Security-Policy', "default-src 'none'; frame-ancestors 'none'")
    const send = (status, body) => { res.writeHead(status); res.end(body) }
    try {
      const { pathname, searchParams: q } = new URL(req.url, origin)
      for (const [key, entry] of pending) if (entry.until <= clock()) pending.delete(key)
      if (req.method === 'GET' && pathname === '/start' && valid(q.get('challenge'))) {
        if (pending.size >= 256) return send(429, 'Try again later')
        const state = nonce(), browser = nonce(), verifier = nonce()
        pending.set(state, { challenge: q.get('challenge'), browser, verifier, until: clock() + 300000 })
        const query = new URLSearchParams({ client_id: client, redirect_uri: redirect, response_type: 'code',
          scope: 'https://www.googleapis.com/auth/youtube.readonly', state,
          code_challenge: hash(verifier), code_challenge_method: 'S256' })
        res.setHeader('Set-Cookie', '__Host-crimson=' + browser + '; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=300')
        res.setHeader('Location', 'https://accounts.google.com/o/oauth2/v2/auth?' + query)
        return send(302, '')
      }
      if (req.method === 'GET' && pathname === '/callback') {
        const state = q.get('state'), entry = pending.get(state)
        if (!entry?.browser || !req.headers.cookie?.split(/; */).includes('__Host-crimson=' + entry.browser)) return send(403, 'Sign-in expired')
        pending.delete(state)
        if (!q.get('code')) return send(400, 'Sign-in cancelled. Return to Crimson and retry.')
        const ticket = nonce()
        pending.set(ticket, { code: q.get('code'), verifier: entry.verifier, challenge: entry.challenge, until: clock() + 90000 })
        const link = 'ymusic-crimson://signin/finish?ticket=' + ticket
        res.setHeader('Content-Type', 'text/html; charset=utf-8')
        res.setHeader('Location', link)
        return send(302, '<a href="' + link + '">Return to Crimson</a>')
      }
      if (req.method !== 'POST' || pathname !== '/library') return send(404, '')
      const ticket = req.headers['x-ticket'], proof = req.headers['x-proof'], entry = pending.get(ticket)
      if (!entry?.code || !valid(proof) || hash(proof) !== entry.challenge) return send(403, '')
      pending.delete(ticket)
      const token = await request('https://oauth2.googleapis.com/token', { method: 'POST', signal: AbortSignal.timeout(12000),
        body: new URLSearchParams({ code: entry.code, code_verifier: entry.verifier, client_id: client,
          client_secret: secret, redirect_uri: redirect, grant_type: 'authorization_code' }) })
      if (!token.ok) return send(401, '')
      const { access_token } = await token.json()
      if (!access_token) return send(401, '')
      async function list(kind) {
        const items = []
        let page = ''
        do {
          const query = new URLSearchParams({ mine: 'true', part: 'snippet', maxResults: '50' })
          if (page) query.set('pageToken', page)
          const reply = await request('https://www.googleapis.com/youtube/v3/' + kind + '?' + query,
            { headers: { Authorization: 'Bearer ' + access_token }, signal: AbortSignal.timeout(10000) })
          if (!reply.ok) throw Error('YouTube unavailable')
          const data = await reply.json()
          for (const row of data.items) {
            const channel = kind === 'subscriptions'
            const id = channel ? row.snippet.resourceId.channelId : row.id
            if (/^[a-zA-Z0-9_-]+$/.test(id)) items.push({ id, title: row.snippet.title, channel })
          }
          page = data.nextPageToken
        } while (page && items.length < 1000)
        return items
      }
      const result = await Promise.all([list('subscriptions'), list('playlists')])
      res.setHeader('Content-Type', 'application/json')
      return send(200, JSON.stringify(result.flat()))
    } catch { send(502, 'Sign-in unavailable') }
  })
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  broker({ origin: process.env.ORIGIN, client: process.env.CLIENT_ID, secret: process.env.CLIENT_SECRET })
    .listen(Number(process.env.PORT || 8080), '127.0.0.1')
}
