# A stand-in for Audiobookshelf 3.0.1 with its rules for sign-in and places, for tests only. Prints what it is asked (never keys).
import json, sys, time, re, threading, math, struct, io, uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from PIL import Image, ImageDraw
port=int(sys.argv[1]); TTL=float(sys.argv[2]) if len(sys.argv)>2 else 3600
def wav(sec,f):
    r=16000; b=bytearray()
    for i in range(sec*r): b+=struct.pack('<h',int(6000*math.sin(2*math.pi*f*i/r)*(0.6+0.4*math.sin(i/r*3))))
    return b'RIFF'+struct.pack('<I',36+len(b))+b'WAVEfmt '+struct.pack('<IHHIIHH',16,1,1,r,r*2,2,16)+b'data'+struct.pack('<I',len(b))+bytes(b)
AUDIO={'11':wav(90,220),'12':wav(60,330),'21':wav(120,180)}
def book(id,title,author,files,chapters,narr,series,desc,col):
    t=0; tr=[]
    for ino in files:
        d=(len(AUDIO[ino])-44)/32000; tr.append({'ino':ino,'duration':d,'startOffset':t,'metadata':{'ext':'.wav','size':len(AUDIO[ino]),'filename':ino+'.wav'}}); t+=d
    return {'id':id,'addedAt':1,'updatedAt':2,'isMissing':False,'mediaType':'book','col':col,'media':{'numTracks':len(tr),'duration':t,'size':sum(x['metadata']['size'] for x in tr),'metadata':{'title':title,'authorName':author,'narratorName':narr,'seriesName':series,'description':desc},'tracks':tr,'chapters':[{'start':a,'end':b,'title':n} for a,b,n in chapters]}}
A,B=str(uuid.UUID(int=1)),str(uuid.UUID(int=2))
BOOKS=[book(A,'The Long Road Home','Ada Writer',['11','12'],[(0,30,'Opening'),(30,90,'The Road'),(90,120,'A Bridge'),(120,150,'Home')],'Sam Voice','Roads #1','<p>A walk that takes longer than planned.</p><p>Second part of the text.</p>',(170,70,40)),
       book(B,'Quiet Harbour','Ben Author',['21'],[(0,60,'Low Tide'),(60,120,'High Tide')],'Kim Reader','','<p>Boats &amp; birds.</p>',(30,90,140))]
# A third argument "many" adds enough books to choose among.
if 'many' in sys.argv[3:]:
    for i,(t,a,n,s) in enumerate([('Roads Again','Ada Writer','Sam Voice','Roads #2'),('The Last Road','Ada Writer, Ben Author','Kim Reader','Roads #10'),('Before the Road','Ada Writer','Sam Voice','Roads #0.5'),('Éclair','Zoë Müller','Kim Reader','Sweets, and More #1'),('Salt','Zoë Müller','Kim Reader','Sweets, and More #2'),('Plain Talk','Lee Speaker, Jr.','Sam Voice','')]):
        x=book(str(uuid.UUID(int=3+i)),t,a,['21'],[(0,120,'All of it')],n,s,'<p>Text.</p>',(60+i*25,90,160-i*20)); x['addedAt']=10+i; BOOKS.append(x)
S={'access':'','until':0,'refresh':'','n':0,'progress':{},'down':False}
def cover(b):
    im=Image.new('RGB',(400,400),b['col']); d=ImageDraw.Draw(im); d.rectangle((40,250,360,262),fill='white'); d.text((40,280),b['media']['metadata']['title'],fill='white'); o=io.BytesIO(); im.save(o,'JPEG'); return o.getvalue()
class H(BaseHTTPRequestHandler):
    protocol_version='HTTP/1.1'
    def log_message(self,*a): pass
    def say(self,code,b=b'',t='application/json',extra={}):
        if not isinstance(b,bytes): b=json.dumps(b).encode()
        self.send_response(code); self.send_header('Content-Type',t); self.send_header('Content-Length',str(len(b)))
        for k,v in extra.items(): self.send_header(k,v)
        self.end_headers()
        try: self.wfile.write(b)
        except Exception: pass
    def tokens(self):
        S['n']+=1; S['access']=f"acc{S['n']}"; S['refresh']=f"ref{S['n']}"; S['until']=time.time()+TTL
        return {'user':{'username':'sam','accessToken':S['access'],'refreshToken':S['refresh']}}
    def go(self,m):
        n=int(self.headers.get('Content-Length') or 0); body=json.loads(self.rfile.read(n) or b'{}') if n else {}
        p=self.path
        if p.startswith('/_test'):
            if p=='/_test/down': S['down']=True
            if p=='/_test/up': S['down']=False
            if p=='/_test/expire': S['until']=0
            if m=='POST': S['progress'][body['id']]=[body['at'],False,int(time.time()*1000)]
            return self.say(200,{'progress':S['progress'],'renewals':S['n']})
        if S['down']: self.close_connection=True; self.connection.close(); return
        print(m,re.sub(r'\?.*','',p),self.headers.get('Range') or '',json.dumps({k:v for k,v in body.items() if k not in('password','username')}) if body else '',flush=True)
        if p=='/status': return self.say(200,{'app':'audiobookshelf','isInit':True})
        if p=='/login': return self.say(200,self.tokens()) if body.get('password')=='test-only' else self.say(401,b'Unauthorized')
        if p=='/auth/refresh': return self.say(200,self.tokens()) if self.headers.get('x-refresh-token')==S['refresh'] else self.say(401,{})
        if p=='/logout': return self.say(200,{})
        if re.match(r'/api/items/[^/]+/cover',p): return self.say(200,cover(next(b for b in BOOKS if b['id'] in p)),'image/jpeg')
        if self.headers.get('Authorization')!='Bearer '+S['access'] or time.time()>S['until']: return self.say(401,b'Unauthorized')
        if p=='/api/libraries': return self.say(200,{'libraries':[{'id':'lib1','mediaType':'book'}]})
        if p.startswith('/api/libraries/lib1/items'): return self.say(200,{'results':BOOKS})
        if p=='/api/me': return self.say(200,{'mediaProgress':[{'libraryItemId':k,'episodeId':None,'currentTime':v[0],'isFinished':v[1],'lastUpdate':v[2]} for k,v in S['progress'].items()]})
        x=re.match(r'/api/me/progress/([^/]+)$',p)
        if x and m=='PATCH':
            total=next(b for b in BOOKS if b['id']==x[1])['media']['duration']; o=S['progress'].setdefault(x[1],[0,False,0]); t=body.get('currentTime')
            if body.get('isFinished') is True: o[1]=True
            elif body.get('isFinished') is False:
                if o[1]: o[0]=0; t=None
                o[1]=False
            if t is not None: o[0]=t; o[1]=total-t<10
            o[2]=body['lastUpdate']; return self.say(200,b'OK')
        x=re.match(r'/api/items/([^/?]+)/file/(\w+)$',p)
        if x:
            a=AUDIO[x[2]]; r=self.headers.get('Range')
            if r:
                f,t=re.match(r'bytes=(\d+)-(\d*)',r).groups(); f=int(f); t=int(t) if t else len(a)-1
                if f>=len(a): return self.say(416,b'')
                return self.say(206,a[f:t+1],'audio/wav',{'Content-Range':f'bytes {f}-{t}/{len(a)}','Accept-Ranges':'bytes'})
            return self.say(200,a,'audio/wav',{'Accept-Ranges':'bytes'})
        x=re.match(r'/api/items/([^/?]+)(\?.*)?$',p)
        if x: return self.say(200,next(b for b in BOOKS if b['id']==x[1]))
        self.say(404,b'')
    def do_GET(self): self.go('GET')
    def do_POST(self): self.go('POST')
    def do_PATCH(self): self.go('PATCH')
print('ready',flush=True); ThreadingHTTPServer(('127.0.0.1',port),H).serve_forever()
