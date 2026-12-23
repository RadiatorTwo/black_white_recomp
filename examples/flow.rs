//! What the lifter assumes about calls (`lift::flow`), looked for in a program:
//! flow <game folder>
//! Flags are not expected to pass a call through a pointer, nor ecx to come back from one: the
//! places that seem to read them (mostly data decoded as code); functions that read flags at
//! their entry; those whose x87 stack does not have one depth at an instruction.
use black_white_recomp::discover::{Code, Program};
use black_white_recomp::game::Game;
use black_white_recomp::lift::flow::{ALL_FLAGS, Analysis, Kind, Known, Out, Steps, flow};
use black_white_recomp::smc::Smc;
use iced_x86::Mnemonic;
use std::collections::HashMap;
use std::path::Path;

const ECX: u16 = 0x200;

fn main() {
    let dir = std::env::args().nth(1).expect("path to the game folder");
    let game = Game::load(Path::new(&dir)).unwrap();
    let mut code = Code::new(&game.all);
    let ranges = game.functions(&mut code);
    let prog = Program::build(&mut code, &ranges);
    let smc = Smc::find(&prog, &mut code, &Default::default());
    let t = std::time::Instant::now();
    let an = Analysis::new(&prog, &mut code, &smc, &Default::default());
    println!("{} functions, {} ms", prog.fns.len(), t.elapsed().as_millis());
    // what an instruction really reads after step `k`, before anything sets it (ending at calls and
    // at jumps through pointers, where the analysis assumes everything read)
    let real = |s: &Steps, k: Option<usize>| {
        let mut found = vec![];
        let mut seen: HashMap<usize, u16> = HashMap::new();
        let next = |k: usize| s.v[k].succ.iter().flatten().copied().collect::<Vec<_>>();
        let watched = ALL_FLAGS | ECX;
        let mut work: Vec<(usize, u16)> = match k {
            Some(k) => next(k).into_iter().map(|t| (t, watched)).collect(),
            None => vec![(0, ALL_FLAGS)],
        };
        while let Some((k, open)) = work.pop() {
            let old = seen.entry(k).or_default();
            if open & !*old == 0 {
                continue;
            }
            *old |= open;
            let x = &s.v[k];
            if x.out == Out::Unknown || matches!(x.kind, Kind::Call(_)) {
                continue;
            }
            // (`push ecx` makes room on the stack)
            if x.uses & open != 0 && !(x.i.mnemonic() == Mnemonic::Push && x.uses & open == ECX) {
                found.push((x.i, x.uses & open));
            }
            // cl or cx written alone: what is read next is that part
            let part = if x.regs & 2 != 0 { ECX } else { 0 };
            let open = open & !x.defs & !x.uses & !part;
            if open != 0 {
                work.extend(next(k).into_iter().map(|t| (t, open)));
            }
        }
        found
    };
    let mut depths = 0;
    let mut modes = 0;
    for (&a, s) in &an.steps {
        for (k, x) in s.v.iter().enumerate() {
            let known = matches!(x.kind, Kind::Call(Some(t)) if an.sums.contains_key(&t));
            if matches!(x.kind, Kind::Call(_)) && !known {
                for (i, m) in real(s, Some(k)) {
                    println!("{:#x} in {a:#x}: `{}`: {m:#x} read by {:#x} `{i}`", x.i.ip32(), x.i, i.ip32());
                }
            }
        }
        if s.v.first().is_some_and(|x| x.i.ip32() == a) {
            for (i, m) in real(s, None) {
                println!("{a:#x} entry: {m:#x} read by {:#x} `{i}`", i.ip32());
            }
        }
        if s.x87 {
            let f = flow(s, a, Known::default(), true, &an.sums, &HashMap::new());
            modes += f.modes as usize;
            if f.conflict {
                depths += 1;
                println!("{a:#x}: x87 depths differ");
            }
        }
    }
    println!("{modes} functions depend on the control word, {depths} with differing x87 depths");
}
