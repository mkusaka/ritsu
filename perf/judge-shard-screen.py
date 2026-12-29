import csv,sys,collections,statistics,pathlib
from statistics import median as med
from pathlib import Path
root=Path(sys.argv[1]); ab='abl' in root.name
old='proto-lazy+9969686a'; base='proto-lazy'; ctrl=base if ab else old
dup=ctrl+'@h32'; target=[base+'+'+r for r in ['30a9b74c','3aeb5ac6','c576e947']] if ab else [base]
refs=[base,'ritsu'] if ab else [old,'ritsu','tokio']
vals={}; cases=[]; cnt={}; headers=[]
for i in [1,2,3]:
 d=root/f'baseline-any-{i}'
 for x in csv.DictReader(open(d/'any.csv')):
  s=x['scenario']; k=(s,x['runtime'],i,int(x['round']),x['metric']); assert k not in vals; vals[k]=float(x['value'])
  if s not in cases: cases.append(s)
 if (d/'help.csv').exists():
  for x in csv.DictReader(open(d/'help.csv')): cnt[x['scenario'],i,x['metric']]=int(x['value'])
print('cases',len(cases),'values',len(vals),'counts',len(cnt)); print(set(k[1] for k in vals));print(set(k[4] for k in cnt) if False else set(k[2] for k in cnt))
rows=[]; counts=[]
def valid(s,a,h,n,m):
 key=(s,a,h,n); v=vals.get(key+(m,)); return v if v and ('closed' not in s or vals.get(key+('client_busiest',),1)<=.9) else None
for s in cases:
 def counts_for(m): return [cnt.get((s,h,m),0) for h in (1,2,3)]
 if counts_for('replies')[0]:
  def share(m,den='replies'):return round(med(x/max(1,y) for x,y in zip(counts_for(m),counts_for(den))),5)
  counts.append([s,*[share(m) for m in ('lookout_wakes','moves','help_requests','help_locks','help_moves','resumed_help_locks','resumed_help_moves')],share('resumed_help_locks','help_locks'),share('resumed_help_moves','help_moves')])
 for m in ['cpu_us','p99_us']+(['per_second'] if 'closed' in s else ['p50_us','p999_us']):
  def ratios(a,b):
   r=[]; ns=[]
   for h in (1,2,3):
    pairs=[(valid(s,a,h,n,m),valid(s,b,h,n,m)) for n in range(5)]; vec=[x/y for x,y in pairs if x and y]; ns.append(len(vec)); r.append(med(vec) if len(vec)>=3 else None)
   return r,ns
  eq,sizes=ratios(dup,ctrl); gate=all(x and .97<=x<=1.03 for x in eq)
  def absolute(a):
   host=[]
   for h in (1,2,3):
    v=[x for n in range(5) if (x:=valid(s,a,h,n,m))];
    if len(v)<3:return None
    host.append(med(v))
   return med(host)
  better=''
  if not ab and all(absolute(a) for a in refs[1:]):better='tokio' if s.startswith('one-worker') else (max if m=='per_second' else min)(refs[1:],key=absolute)
  for a in target:
   for b in refs:
    r,ns=ratios(a,b); ratio=med(r) if all(r) else None; ok=gate and ratio is not None
    tag='?' if not ok else 'report' if s.startswith('closed-5000') and m=='p99_us' else 'miss' if (ratio<.98 if m=='per_second' else ratio>1.03) else 'ok'
    def fmt(x):return '' if x is None else round(x,5)
    rows.append([s,m,a,b,tag,fmt(ratio),better,*map(fmt,eq),*sizes,*map(fmt,r),*ns])
with open(root/'judge.csv','w') as f:
 w=csv.writer(f);w.writerow('case metric arm ref gate median better eq1 eq2 eq3 n1 n2 n3 ratio1 ratio2 ratio3 pairs1 pairs2 pairs3'.split());w.writerows(rows)
with open(root/'counts.csv','w') as f:
 w=csv.writer(f);w.writerow('case lookout moves requests attempts helped resumed moved stale_attempt_share stale_move_share'.split());w.writerows(counts)
print('equal',collections.Counter('ok' if all(x and .97<=x<=1.03 for x in z[7:10]) else '?' for z in rows[::len(target)*len(refs)]))
for a in target:
 for b in refs:
  seen=[z for z in rows if z[2:4]==[a,b]];print(a,b,collections.Counter(z[4] for z in seen)); print(' '.join(f'{z[0]}/{z[1]}={z[5]}' for z in seen if z[4]=='miss'))
