// link <server pid> <buffer bytes> <delay ms>: a 100 Mbit port with a small buffer between two namespaces.
use std::{collections::VecDeque,sync::{Arc,Mutex,Condvar,atomic::{AtomicU64,Ordering::*}},time::{Duration,Instant},io::{Read,Write},fs::File,os::fd::AsRawFd};
extern "C" { fn ioctl(fd:i32,r:u64,...)->i32; fn setns(fd:i32,t:i32)->i32; }
fn tun(name:&str)->File{ let f=File::options().read(true).write(true).open("/dev/net/tun").unwrap(); let mut r=[0u8;40]; r[..name.len()].copy_from_slice(name.as_bytes()); r[16..18].copy_from_slice(&0x1001u16.to_le_bytes()); assert!(unsafe{ioctl(f.as_raw_fd(),0x400454ca,r.as_mut_ptr())}>=0); f}
type Q=Arc<(Mutex<VecDeque<(Instant,Vec<u8>)>>,Condvar)>;
fn send(q:Q,mut to:File){ std::thread::spawn(move||loop{ let (at,p)={let mut g=q.0.lock().unwrap(); loop{ if let Some(x)=g.pop_front(){break x} g=q.1.wait(g).unwrap();}}; let n=Instant::now(); if at>n {std::thread::sleep(at-n)} let _=to.write(&p);});}
fn main(){ let a:Vec<String>=std::env::args().collect(); let buf:f64=a[2].parse().unwrap(); let delay=Duration::from_millis(a[3].parse().unwrap());
 let b=tun("tb"); let ns=File::open(format!("/proc/{}/ns/net",a[1])).unwrap(); assert_eq!(unsafe{setns(ns.as_raw_fd(),0x40000000)},0); let mut s=tun("ta");
 let (d,u):(Q,Q)=Default::default(); send(d.clone(),b.try_clone().unwrap()); send(u.clone(),s.try_clone().unwrap());
 let mut b2=b; std::thread::spawn(move||{let mut p=vec![0;2000]; loop{let n=b2.read(&mut p).unwrap(); u.0.lock().unwrap().push_back((Instant::now()+delay,p[..n].to_vec())); u.1.notify_one();}});
 let rate=11_900_000.0; let (drops,all)=(Arc::new(AtomicU64::new(0)),Arc::new(AtomicU64::new(0))); let (x,y)=(drops.clone(),all.clone());
 std::thread::spawn(move||loop{std::thread::sleep(Duration::from_secs(5)); eprintln!("  link: {} of {} packets dropped",x.swap(0,Relaxed),y.swap(0,Relaxed));});
 let e=|k:&str|std::env::var(k).ok().and_then(|v|v.parse::<f64>().ok()).unwrap_or(0.0); let (loss,every,out)=(e("LOSS"),e("EVERY"),e("OUT")); let begun=Instant::now(); let mut seed=88172645463325252u64;
 let mut free=Instant::now(); let mut p=vec![0;2000];
 loop{ let n=s.read(&mut p).unwrap(); let now=Instant::now(); all.fetch_add(1,Relaxed); seed^=seed<<13; seed^=seed>>7; seed^=seed<<17; let t=begun.elapsed().as_secs_f64(); if ((seed>>11) as f64/9007199254740992.0)<loss || (every>0.0 && t>5.0 && t%every<out) {drops.fetch_add(1,Relaxed); continue} if free<now {free=now} if (free-now).as_secs_f64()*rate+n as f64>buf {drops.fetch_add(1,Relaxed); continue}
  free+=Duration::from_secs_f64((n+38) as f64/rate); d.0.lock().unwrap().push_back((free,p[..n].to_vec())); d.1.notify_one(); } }
