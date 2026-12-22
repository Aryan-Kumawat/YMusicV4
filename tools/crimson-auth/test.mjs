import test from 'node:test'
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { broker } from './server.mjs'

test('browser state, proof, cancellation, expiry, single use and read-only library', async t => {
  let now = 0
  const upstream = []
  const app = broker({ origin: 'https://example.org', client: 'test', secret: 'fixture', clock: () => now,
    request: async (url, options) => {
      upstream.push(url)
      if (url.endsWith('/token')) {
        assert.equal(options.body.get('code'), 'sample')
        return Response.json({access_token: 'fixture-only'})
      }
      assert.equal(options.headers.Authorization, 'Bearer fixture-only')
      return Response.json({items: [{id:'PLone',snippet:{title:'Music',resourceId:{channelId:'UCone'}}}]})
    } })
  await new Promise(resolve => app.listen(0,'127.0.0.1',resolve))
  t.after(() => app.close())
  const base = 'http://127.0.0.1:' + app.address().port
  const proof = 'b'.repeat(43)
  const digest = createHash('sha256').update(proof).digest('base64url')
  async function start() {
    const response = await fetch(base + '/start?challenge=' + digest, {redirect:'manual'})
    const url = new URL(response.headers.get('location'))
    assert.equal(url.hostname, 'accounts.google.com')
    assert.equal(url.searchParams.get('scope'), 'https://www.googleapis.com/auth/youtube.readonly')
    const cookie = response.headers.get('set-cookie').split(';')[0]
    return (code = '&code=sample', value = cookie) => fetch(base + '/callback?state=' + url.searchParams.get('state') + code,
      {redirect:'manual',headers:{cookie:value}})
  }
  const expire = await start()
  now += 310000
  assert.equal((await expire()).status,403)
  const cancel = await start()
  assert.equal((await cancel('&error=access_denied')).status,400)
  const callback = await start()
  assert.equal((await callback(undefined,'other')).status,403)
  const response = await callback()
  const link = new URL(response.headers.get('location'))
  assert.equal(link.protocol,'ymusic-crimson:')
  assert.equal((await callback()).status,403)
  const claim = key => fetch(base+'/library',{method:'POST',headers:{'X-Proof':key,'X-Ticket':link.searchParams.get('ticket')}})
  assert.equal((await claim('a'.repeat(43))).status,403)
  assert.equal(upstream.length,0)
  assert.deepEqual(await (await claim(proof)).json(),[
    {id:'UCone',title:'Music',channel:true},{id:'PLone',title:'Music',channel:false}
  ])
  assert.equal((await claim(proof)).status,403)
  assert.equal(upstream.length,3)
})
