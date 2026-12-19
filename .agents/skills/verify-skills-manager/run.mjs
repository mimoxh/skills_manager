#!/usr/bin/env node
import {createServer} from 'vite'
import {createRequire} from 'node:module'
import {mkdtempSync, mkdirSync, rmSync, appendFileSync, statSync} from 'node:fs'
import {tmpdir} from 'node:os'
import assert from 'node:assert/strict'
const {chromium} = createRequire(process.cwd()+'/.temp/verify/package.json')('playwright-core')
const task = process.argv[2]
assert(['doctor','mode','palette','sidebar'].includes(task))
mkdirSync('.temp/proof',{recursive:true})
const out = mkdtempSync('.temp/proof/'+task+'-')
console.log(out)
const log = data => appendFileSync(out+'/events.jsonl', JSON.stringify(data)+'\n')
const cacheDir = mkdtempSync(tmpdir()+'/skills-vite-')
let server, browser, page
const shot = name => page.screenshot({animations:'disabled',path:out+'/'+name+'.png'})
async function click(target) {
  log({click:target.toString()})
  await target.click()
}
async function inspect() {
  const state = await page.evaluate(()=>({
    url:location.origin, title:document.title, storage:{...localStorage},
    ...document.documentElement.dataset
  }))
  log(state)
  return state
}
try {
  server = await createServer({cacheDir, server:{host:'127.0.0.1',port:5173,hmr:false}})
  await server.listen()
  const url = server.resolvedUrls.local[0]
  browser = await chromium.launch({channel:'chrome'})
  page = await browser.newPage({colorScheme:'light'})
  page.setDefaultTimeout(8000)
  page.on('pageerror', error=>log({error:error.message}))
  await page.route('**/*', route=>new URL(route.request().url()).origin===new URL(url).origin ?
    route.continue() : (log({blocked:route.request().url()}),route.abort()))
  await page.goto(url)
  const trigger = page.getByTitle('切换主题')
  const button = name=>page.getByRole('button',{name,exact:true})
  await trigger.click({trial:true})
  const initial = await inspect()
  assert.equal(initial.title,'Skills Manager')
  assert.equal(initial.url,new URL(url).origin)
  assert.deepEqual(initial.storage,{})
  assert.equal(initial.theme,'light')
  assert.equal(initial.palette,'m3-cobalt')
  await shot('doctor')
  if(task==='sidebar'){
    await click(page.getByTitle('收纳侧边栏'))
    await page.getByTitle('展开侧边栏').waitFor()
    await shot('collapsed')
    await click(page.getByTitle('展开侧边栏'))
    await page.getByTitle('收纳侧边栏').waitFor()
  } else if(task!=='doctor'){
    const mode = task==='mode'
    const key = 'skills-manager.'+(mode?'theme':'palette')
    const field = mode?'theme':'palette'
    for(const [entry,label,value] of [
      ['menu',mode?'深色':'莓果 · 湖青',mode?'dark':'m3-berry'],
      ['settings',mode?'浅色':'钴蓝 · 杏橙',mode?'light':'m3-cobalt']
    ]){
      await click(entry==='menu'?trigger:button('设置'))
      const choice = mode ? button(label) : page.locator(entry==='menu'?'[role=menuitemradio]':'.settings-theme-option').filter({hasText:label})
      await choice.waitFor()
      await shot(entry+'-before')
      await click(choice)
      await page.locator('html[data-'+field+'="'+value+'"]').waitFor()
      assert.equal((await inspect()).storage[key],value)
      await shot(entry+'-after')
      await page.reload()
      await trigger.waitFor()
      const saved = await inspect()
      assert.equal(saved.storage[key],value)
      assert.equal(saved[field],value)
      await shot(entry+'-reload')
    }
  }
  await shot('end')
} catch(error) {
  log({failure:String(error)})
  if(page) await shot('failure').catch(()=>{})
  throw error
} finally {
  try { await browser?.close() }
  finally {
    try { await server?.close() }
    finally { rmSync(cacheDir,{recursive:true,force:true}) }
  }
  log({closed:true,cacheDir})
}
for(const file of ['events.jsonl','doctor.png','end.png']) assert(statSync(out+'/'+file).size)
console.log('PASS',task)
