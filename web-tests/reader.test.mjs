// From the repository root, run node --test web-tests/reader.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const read = path => readFileSync(new URL("../"+path,import.meta.url),"utf8").replace(/\r\n/g,"\n");
const script = read("docs/index.html").split("<script>")[1].split("</script>")[0];
const { PAGES, CHUNKS, PRESETS, answer, preferred, verify, audit, csv } = runInNewContext(
  script + "\n({PAGES, CHUNKS, PRESETS, answer, preferred, verify, audit, csv})"
);

test("the offline fixture and every span agree with the four actual sample pages", () => {
  const source = read("examples/sample_document.txt").split(/^--- PAGE \d+ ---$/m)
    .slice(1).map(p => p.replace(/^\n+|\n+$/g,""));
  assert.equal(source.length,4);
  assert.deepEqual(Array.from(PAGES),source);
  assert.equal(CHUNKS.length,7);
  for (const chunk of CHUNKS) {
    assert.ok(chunk.text.length <= 700);
    assert.equal(Array.from(chunk.claims,c => c.text).join(chunk.table ? "\n" : " "),chunk.text);
    for (const claim of chunk.claims) {
      assert.equal(verify(claim),true);
      assert.equal(source[claim.page-1].slice(claim.start,claim.end),claim.text);
      assert.equal(verify({...claim,start:claim.start+1}),false);
      assert.equal(verify({...claim,text:"changed"}),false);
    }
  }
});

test("README cooling example reproduces BM25 and exact ordered citations", () => {
  const r = answer(PRESETS[0]);
  assert.equal(r.top.toFixed(2),"7.97");
  assert.equal(r.confidence,1);
  assert.deepEqual(Array.from(r.claims,c => [c.page,c.start,c.end]),[[1,193,287],[1,288,358],[4,179,212]]);
  assert.equal(preferred(r).start,193);
  assert.equal(preferred(r,4).start,179);
  assert.equal(preferred(r,3),undefined);
});

test("the relevant row or sentence is focused even if another page is cited first", () => {
  assert.match(preferred(answer(PRESETS[1])).text,/12 minutes/);
  assert.equal(preferred(answer(PRESETS[2])).text,"Chilled water supply | 9 C | 11 C");
  assert.equal(preferred(answer("critical threshold for supply air temperature in the table")).text,
    "Supply air temperature | 24 C | 27 C");
  const target = preferred(answer("What is the power usage effectiveness target?"));
  assert.equal(target.text,"Power usage effectiveness is measured monthly against a target of 1.35.");
  assert.equal(target.start,214);
  assert.equal(target.end,285);
  assert.equal(preferred(answer("humidity")).page,2);
});

test("each refusal gate leaves no citations or stale selection", () => {
  for (const [question,reason] of [
    ["the is",/Enter a topic/],["cafeteria menu",/No handbook/],[PRESETS[3],/20%.*65%/],
    ["supply",/BM25/],["alarm fuel coil threshold handbook",/20%.*30%/]
  ]) {
    const r = answer(question);
    assert.match(r.refusal,reason);
    assert.equal(r.claims.length,0);
    assert.equal(preferred(r),undefined);
    assert.equal(audit(r).refused,true);
  }
});

test("exports preserve exact source offsets and escape CSV quotes and formula prefixes", () => {
  const q = '= "battery", runtime';
  const report = audit(answer(q));
  assert.equal(report.summary.total_citations,1);
  assert.equal(report.summary.verified,1);
  const row = report.citations[0];
  assert.equal(row.question,q);
  assert.equal(row.found_text,PAGES[row.page_number-1].slice(row.start_char,row.end_char));
  assert.equal(row.found_text,row.quoted_text);
  assert.ok(csv(report.citations).includes('"\'= ""battery"", runtime"'));
});
