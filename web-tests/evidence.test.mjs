import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';

const html=readFileSync(new URL('../docs/index.html',import.meta.url),'utf8');
const script=html.split('<script>')[1].split('</script>')[0];
const {answer,audit,termEvidence,verify,PRESETS}=runInNewContext(script+'\n({answer,audit,termEvidence,verify,PRESETS})');

test('terms link to exact verified spans and repeated words are folded',()=>{
  const result=answer(PRESETS[0]+' cooling');
  const entries=termEvidence(result);
  assert.equal(entries.filter(e=>e.term==='cooling').length,1);
  assert.ok(entries.some(e=>e.claim));
  for(const entry of entries.filter(e=>e.claim)) assert.ok(verify(entry.claim));
});

test('a refused query can still match a passage without yielding citations',()=>{
  const result=answer('battery zephyr marmalade croissant');
  const data=audit(result);
  assert.equal(data.refused,true);
  assert.equal(data.citations.length,0);
  assert.ok(data.evidence.some(e=>e.state==='retrieved'));
  assert.ok(data.evidence.some(e=>e.state==='absent'));
  assert.ok(data.evidence.every(e=>e.page===null));
  assert.equal(termEvidence(answer('the and of')).length,0);
});
