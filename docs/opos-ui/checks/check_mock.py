# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline CSS geometry/content audit. Written by gpt-6-astra via Codex CLI.
Run: python3 checks/check_mock.py (from docs/opos-ui/); or python3 docs/opos-ui/checks/check_mock.py (from the repository root)
This computes specified border boxes; it is not a browser render or font-layout test.
"""
from pathlib import Path
from html.parser import HTMLParser
from itertools import combinations
import base64
import hashlib
import json
import re

CHECKS = Path(__file__).resolve().parent
ROOT = CHECKS.parent
SOURCE = CHECKS / 'baseline-v2'
html = (ROOT / 'mock.html').read_text()

class Node:
    def __init__(self, tag, attrs=(), parent=None):
        self.tag, self.attrs, self.parent = tag, dict(attrs), parent
        self.children, self.parts = [], []
    @property
    def classes(self):
        return set(self.attrs.get('class', '').split())
    def text(self):
        return ''.join(self.parts) + ''.join(c.text() for c in self.children)
    def ancestors(self):
        p = self.parent
        while p:
            yield p
            p = p.parent
    def descendants(self):
        for c in self.children:
            yield c
            yield from c.descendants()

class Document(HTMLParser):
    void = {'area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'param', 'source', 'track', 'wbr'}
    def __init__(self, source):
        super().__init__(convert_charrefs=True)
        self.root = self.current = Node('document')
        self.feed(source)
        assert self.current is self.root, 'Unclosed markup'
    def handle_starttag(self, tag, attrs):
        n = Node(tag, attrs, self.current)
        self.current.children.append(n)
        if tag not in self.void:
            self.current = n
    def handle_endtag(self, tag):
        assert self.current.tag == tag, (self.current.tag, tag)
        self.current = self.current.parent
    def handle_data(self, data):
        self.current.parts.append(data)

nodes = list(Document(html).root.descendants())
frames = [n for n in nodes if 'frame' in n.classes]
states = [n for n in nodes if 'state' in n.classes]
ids = [n.attrs['id'] for n in frames + states]
assert len(ids) == len(set(ids)) == 20

# Mirror the explicit :target CSS rules, checked below to prevent silent drift.
expected_rules = [
    '#f5:has(#f5b:target) .base', '#f7:has(#f7b:target) .base',
    '#f8:has(.state:target) .base', '#f11:has(.state:target) .base',
    '#f5:has(#f5b:target) .clear', '#f7:has(#f7b:target) .ready',
    '#f8:has(#f8b:target) .second', '#f8:has(#f8c:target) .third',
    '#f11:has(#f11b:target) .first-confirm', '#f11:has(#f11c:target) .second-confirm',
    '#f9:has(#f9a:target) .detail', '#f9:target .detail', '#f9:has(#f9b:target) .list',
]
assert all(rule in html for rule in expected_rules)
variant = {'f5b': 'clear', 'f7b': 'ready', 'f8b': 'second', 'f8c': 'third',
           'f11b': 'first-confirm', 'f11c': 'second-confirm'}

def visible(n, target):
    for a in [n, *n.ancestors()]:
        c = a.classes
        if 'state' in c:
            return False
        if 'frame' in c and target and target not in {a.attrs['id'], *(d.attrs.get('id') for d in a.descendants() if 'state' in d.classes)}:
            return False
        if 'variant' in c and variant.get(target) not in c:
            return False
        if 'base' in c and target in variant:
            frame = next(p for p in a.ancestors() if 'frame' in p.classes)
            if target.startswith(frame.attrs['id']):
                return False
        if 'canvas' in c and ((target in ('f9', 'f9a') and 'detail' in c) or (target == 'f9b' and 'list' in c)):
            return False
    return True

def css(selector):
    m = re.search(r'(?m)^' + re.escape(selector) + r'\s*\{([^}]+)\}', html)
    assert m, selector
    return dict((k.strip(), v.strip()) for k,v in re.findall(r'([\w-]+)\s*:\s*([^;]+)', m[1]))

def px(value):
    assert value.endswith('px'), value
    return float(value[:-2])

assert 'box-sizing: border-box' in html
assert css('.slot') == {'position':'absolute', 'inset':'var(--y) auto auto var(--x)', 'width':'var(--w)', 'height':'var(--h)'}
assert css('.panel')['position'] == 'relative'
assert css('.key')['flex-shrink'] == '0'
assert css('.key-row')['justify-content'] == 'center'
assert css('.keyboard')['grid-template-rows'] == 'repeat(5, 48px)'
assert css('.key')['padding'] == '0'
assert css('.dual')['grid-template-columns'] == 'var(--panel) var(--hinge) var(--panel)'
panel_w, panel_h, hinge = (px(css(':root')[k]) for k in ('--panel', '--height', '--hinge'))
stroke = px(css(':root')['--stroke-width'])

slots = [n for n in nodes if '--x:' in n.attrs.get('style', '')]
assert all('slot' in n.classes for n in slots)

def rect(n):
    v = dict((k,float(v)) for k,v in re.findall(r'--([xywh]):\s*([\d.]+)px', n.attrs['style']))
    assert set(v) == set('xywh')
    x,y,w,h = (v[k] for k in 'xywh')
    container = next(p for p in n.ancestors() if 'slot' in p.classes or 'panel' in p.classes)
    if 'slot' in container.classes:
        cx,cy,_,_ = rect(container)
        border = stroke if container.classes & {'card','control','field'} else 0
        x,y = x+cx+border, y+cy+border
    return (x,y,w,h)

def contains(outer, inner):
    x,y,w,h = outer; a,b,c,d = inner
    return x <= a and y <= b and a+c <= x+w+1e-7 and b+d <= y+h+1e-7

def overlaps(a,b):
    x,y,w,h=a; X,Y,W,H=b
    return min(x+w,X+W)-max(x,X)>1e-7 and min(y+h,Y+H)-max(y,Y)>1e-7

panel_views = positioned_instances = key_instances = 0
coverage = set()
key_bounds = []
per_state = {}
for target in [None, *ids]:
    counts = {'panels':0, 'positioned_boxes':0, 'keys':0}
    for panel in [n for n in nodes if 'panel' in n.classes and visible(n,target)]:
        panel_views += 1; counts['panels'] += 1
        active = [n for n in panel.descendants() if n in slots and visible(n,target)]
        boxes = []
        for n in active:
            box = rect(n)
            assert contains((0,0,panel_w,panel_h),box), ('Panel bounds',target,n.text()[:50],box)
            parent = next(p for p in n.ancestors() if 'slot' in p.classes or 'panel' in p.classes)
            if 'slot' in parent.classes:
                assert contains(rect(parent),box), ('Parent bounds',target,n.text()[:50])
            if n.tag in {'a','button','input','textarea'}:
                assert box[2]>=48 and box[3]>=48
            boxes.append((n,box));coverage.add(n)
        for (a,ar),(b,br) in combinations(boxes,2):
            if a not in b.ancestors() and b not in a.ancestors():
                assert not overlaps(ar,br), ('Overlap',target,a.text()[:50],b.text()[:50])
        positioned_instances += len(active); counts['positioned_boxes'] += len(active)
        for keyboard in [n for n in active if 'keyboard' in n.classes]:
            kx,ky,kw,kh = rect(keyboard)
            rows = keyboard.children
            assert len(rows)==5
            gap=px(css('.keyboard')['gap']);row_gap=px(css('.key-row')['gap'])
            keys=[]
            for row_index,row in enumerate(rows):
                dimensions=[]
                for key in row.children:
                    rule=css('.key').copy()
                    for extra in ('space','return'):
                        if extra in key.classes:rule.update(css('.key.'+extra))
                    w,h=px(rule['width']),px(rule['height'])
                    assert w>=48 and h>=48
                    dimensions.append((w,h))
                total=sum(w for w,h in dimensions)+row_gap*(len(dimensions)-1)
                x=kx+(kw-total)/2
                for key,(w,h) in zip(row.children,dimensions):
                    box=(x,ky+row_index*(48+gap),w,h)
                    assert contains((kx,ky,kw,kh),box) and contains((0,0,panel_w,panel_h),box)
                    keys.append((key,box));x+=w+row_gap
            for (a,ar),(b,br) in combinations(keys,2): assert not overlaps(ar,br)
            for key,kr in keys:
                for n,nr in boxes:
                    if n is not keyboard:assert not overlaps(kr,nr)
            key_instances+=len(keys);counts['keys']+=len(keys)
            if target=='f10':
                key_bounds=[{'key':k.attrs.get('aria-label',k.text()),'box':list(r)} for k,r in keys]
    per_state[target or 'gallery']=counts
assert coverage == set(slots), 'A positioned box was never checked'
assert len(key_bounds)==33
assert [k['key'] for k in key_bounds] == list('QWERTYUIOPASDFGHJKL')+['Shift']+list('ZXCVBNM')+['Delete (backspace)']+list(',.?')+['Space','Return']

# Content/integrity checks beyond static bounds.
# Historical reviews are packaged in reviews/; this checker does not verify their integrity.
review_integrity = 'Not measured: historical reviews in reviews/ are not integrity-checked by this script'
original=(SOURCE/'mock.html').read_text()
for pattern in (r'@font-face[^\n]+', r'<script>.*?</script>'):
    assert re.findall(pattern,html,re.S)==re.findall(pattern,original,re.S)
assert html.count('@font-face')==4
script=re.search(r'<script>(.*?)</script>',html,re.S)[1]
digest=base64.b64encode(hashlib.sha256(script.encode()).digest()).decode()
assert f"'sha256-{digest}'" in html
for n in nodes:
    for attr in ('src','href'):
        if attr in n.attrs: assert n.attrs[attr].startswith(('#','data:'))
assert all(u.startswith('data:') for u in re.findall(r'url\([\'"]?([^\)\'"]+)',html))
assert html.count('Mockup with example values — not a screenshot of the running app') == original.count('Mockup with example values — not a screenshot of the running app')
duo=[n for n in nodes if n.tag=='article' and 'answer' in n.classes and 'On this Duo' in n.text()]
assert len(duo)==6
for n in duo:
    assert 'Off' in n.text() and 'Done' not in n.text()
    assert not any(c.classes & {'metrics','answer-value'} for c in n.descendants())
computer=[n for n in nodes if n.tag=='article' and 'answer' in n.classes and 'On the computer' in n.text()]
assert len(computer)==6 and all('Done' in n.text() for n in computer)
assert 'Not measured · 16 words' in html
clear=next(n for n in nodes if n.attrs.get('aria-label')=='Clear history?')
assert 'Delete saved questions and answers from this Duo?' in clear.text()
assert {'Cancel','Clear'} <= {n.text() for n in clear.descendants() if n.tag in {'a','button'}}
brief=(ROOT/'DESIGN-BRIEF.md').read_text()
old_questions=[l for l in (SOURCE/'DESIGN-BRIEF.md').read_text().splitlines() if re.match(r'\d+\. \*\*Q\d+ ',l)]
new_questions=[l for l in brief.splitlines() if re.match(r'\d+\. \*\*Q\d+ ',l)]
assert len(old_questions)==len(new_questions)==10
assert old_questions==new_questions
assert all('**DEFAULT (deferred by owner):** ' in q for q in new_questions)
# All specified revision citations in editable documents must be qualified locally.
for name in ('DESIGN-BRIEF.md','DESIGN.md','MOCK-SPEC.md','CHANGES.md'):
    for line in (ROOT/name).read_text().splitlines():
        if re.search(r'751eb7d|f2e596d|0e79c75|f35e69a|9113763|8e889e6',line):
            assert 'unverified' in line and re.search(r'(?:opos-gpu-link|old-phone-os)/', line),(name,line)
report={'result':'PASS', 'method':'Static CSS border-box calculation, not browser rendering',
        'fragment_states':len(ids),'gallery_states':1,'panel_views':panel_views,
        'unique_positioned_boxes':len(slots),'positioned_box_instances':positioned_instances,
        'unique_keys':len(key_bounds),'key_instances':key_instances,
        'min_key_width':min(k['box'][2] for k in key_bounds),'min_key_height':min(k['box'][3] for k in key_bounds),
        'overlap_errors':0,'bounds_errors':0,'per_state':per_state,'keyboard_boxes':key_bounds,
        'review_integrity':review_integrity,
        'content_integrity':'PASS: fonts/script preserved, CSP valid, no external resources, 6 Off cards, 6 computer results, Rewrite unmeasured, 10 defaults preserved, revision qualifiers'}
(CHECKS/'check-results.json').write_text(json.dumps(report,indent=2)+'\n')
print(json.dumps({k:v for k,v in report.items() if k not in ('per_state','keyboard_boxes')},indent=2))
