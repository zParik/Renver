//! Which program's sound belongs to which track.
//!
//! Windows records a process together with all it started, so one program can
//! hold the sound of another. Which programs are recorded has to be chosen so
//! that no sound is in two tracks.

use crate::processes::Tree;

/// Program files of Discord clients, in lower case and without `.exe`: the
/// official client as stable, Canary, PTB and development build, then Vesktop,
/// Equibop, Legcord and WebCord.
const DISCORD_PROGRAMS: [&str; 8] = ["discord", "discordcanary", "discordptb", "discorddevelopment", "vesktop", "equibop", "legcord", "webcord"];

/// The processes to record, each with all it started. No process is in the
/// trees of two of them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub game: Vec<u32>,
    pub discord: Vec<u32>,
    pub background: Vec<u32>,
    /// Play sound that is not recorded, because it cannot be told apart from
    /// that of the game, Discord or Renver.
    pub skipped: Vec<u32>,
}

/// Whether the program file `exe` is a Discord client.
pub fn is_discord(exe: &str) -> bool {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_lowercase();
    DISCORD_PROGRAMS.contains(&name.strip_suffix(".exe").unwrap_or(&name))
}

/// Chooses what to record of the processes in `playing`. `game` and `discord`
/// are all processes of those programs, also silent ones, and `own` is Renver.
pub fn plan(tree: &Tree, playing: &[u32], game: &[u32], discord: &[u32], own: u32) -> Plan {
    // Whether the tree of `root` holds one of `pids`.
    let holds = |root: u32, pids: &[u32]| pids.iter().any(|&pid| tree.contains(root, pid));
    let within = |pid: u32, roots: &[u32]| roots.iter().any(|&root| tree.contains(root, pid));
    // Those that no other one holds, each once.
    let topmost = |pids: Vec<u32>| {
        let mut roots: Vec<u32> = Vec::new();
        for &pid in &pids {
            if !roots.contains(&pid) && !pids.iter().any(|&other| other != pid && tree.contains(other, pid)) {
                roots.push(pid);
            }
        }
        roots
    };
    let others = |pids: &[u32]| pids.iter().copied().filter(|&pid| pid != own).collect::<Vec<u32>>();
    let (playing, game, discord) = (others(playing), others(game), others(discord));

    let mut plan = Plan { game: topmost(game.iter().copied().filter(|&pid| holds(pid, &playing)).collect()), ..Plan::default() };

    let talking: Vec<u32> = playing.iter().copied().filter(|pid| discord.contains(pid)).collect();
    let apart = |pid: u32| !holds(pid, &game) && !tree.contains(pid, own) && !within(pid, &plan.game);
    plan.discord = topmost(discord.iter().copied().filter(|&pid| holds(pid, &talking) && apart(pid)).collect());

    let mut background = Vec::new();
    for pid in playing {
        if within(pid, &plan.game) || within(pid, &plan.discord) {
            continue;
        }
        if holds(pid, &game) || holds(pid, &discord) || tree.contains(pid, own) {
            plan.skipped.push(pid);
        } else {
            background.push(pid);
        }
    }
    plan.background = topmost(background);
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processes::Process;

    const OWN: u32 = 99;

    fn tree(pairs: &[(u32, u32)]) -> Tree {
        let processes: Vec<_> = pairs.iter().map(|&(pid, parent)| Process { pid, parent, created: 0, exe: String::new() }).collect();
        Tree::new(&processes)
    }

    fn planned(game: &[u32], discord: &[u32], background: &[u32], skipped: &[u32]) -> Plan {
        Plan { game: game.to_vec(), discord: discord.to_vec(), background: background.to_vec(), skipped: skipped.to_vec() }
    }

    #[test]
    fn discord_clients_are_known_by_their_program_file() {
        for exe in [
            r"C:\Users\Zoë\AppData\Local\Discord\app-1.0.9\Discord.exe",
            "DiscordCanary.exe",
            r"C:\Users\a\AppData\Local\vesktop\Vesktop.exe",
            "discordptb.EXE",
        ] {
            assert!(is_discord(exe), "{exe}");
        }
        for exe in ["discordia.exe", r"C:\Discord\Update.exe", "notdiscord.exe", "Discord.exe.bak", ""] {
            assert!(!is_discord(exe), "{exe}");
        }
    }

    #[test]
    fn a_launcher_is_skipped_and_the_game_it_started_is_not() {
        let tree = tree(&[(10, 1), (20, 10), (30, 1), (31, 30)]);
        assert_eq!(plan(&tree, &[10, 20, 31], &[20], &[], OWN), planned(&[20], &[], &[31], &[10]));
    }

    #[test]
    fn discord_is_recorded_from_its_topmost_process() {
        let tree = tree(&[(40, 1), (41, 40)]);
        assert_eq!(plan(&tree, &[41], &[], &[40, 41], OWN), planned(&[], &[40], &[], &[]));
    }

    #[test]
    fn a_game_that_discord_started_is_not_in_the_discord_track() {
        let tree = tree(&[(40, 1), (41, 40), (20, 40)]);
        assert_eq!(plan(&tree, &[20, 41], &[20], &[40, 41], OWN), planned(&[20], &[41], &[], &[]));
        assert_eq!(plan(&tree, &[20, 40, 41], &[20], &[40, 41], OWN), planned(&[20], &[41], &[], &[40]));
    }

    #[test]
    fn a_game_counts_while_it_is_silent() {
        let tree = tree(&[(10, 1), (20, 10)]);
        assert_eq!(plan(&tree, &[10], &[20], &[], OWN), planned(&[], &[], &[], &[10]));
    }

    #[test]
    fn of_a_game_with_several_processes_the_topmost_is_recorded() {
        let tree = tree(&[(20, 1), (21, 20), (22, 21)]);
        assert_eq!(plan(&tree, &[22], &[22, 20], &[], OWN), planned(&[20], &[], &[], &[]));
    }

    #[test]
    fn of_programs_within_each_other_the_outer_one_is_recorded() {
        let tree = tree(&[(50, 1), (51, 50)]);
        assert_eq!(plan(&tree, &[51, 50], &[], &[], OWN), planned(&[], &[], &[50], &[]));
    }

    #[test]
    fn renver_is_never_recorded_nor_a_program_that_started_it() {
        let tree = tree(&[(60, 1), (OWN, 60), (61, 60), (62, OWN)]);
        assert_eq!(plan(&tree, &[60, 61, OWN, 62], &[], &[], OWN), planned(&[], &[], &[61, 62], &[60]));
    }

    #[test]
    fn a_program_that_started_discord_is_skipped() {
        let tree = tree(&[(70, 1), (40, 70)]);
        assert_eq!(plan(&tree, &[70, 40], &[], &[40], OWN), planned(&[], &[40], &[], &[70]));
    }

    /// Numbers that are the same in every run.
    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: u32) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % u64::from(limit)) as u32
        }
    }

    #[test]
    fn no_process_is_in_the_trees_of_two_planned_ones() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        for round in 0..500 {
            let count = 2 + random.below(30);
            // Any process may name any other as its parent, itself included.
            let processes: Vec<_> = (1..=count)
                .map(|pid| Process { pid, parent: random.below(count + 1), created: u64::from(random.below(20)), exe: String::new() })
                .collect();
            let tree = Tree::new(&processes);
            let mut some = |one_in: u32| (1..=count).filter(|_| random.below(one_in) == 0).collect::<Vec<u32>>();
            let (playing, game) = (some(2), some(8));
            let discord: Vec<u32> = some(5).into_iter().filter(|pid| !game.contains(pid)).collect();
            let own = 1 + random.below(count);

            let plan = plan(&tree, &playing, &game, &discord, own);
            let case = || format!("round {round}: {processes:?}, playing {playing:?}, game {game:?}, discord {discord:?}, own {own}: {plan:?}");
            let roots = [&plan.game[..], &plan.discord, &plan.background].concat();
            for pid in 1..=count {
                let within = roots.iter().filter(|&&root| tree.contains(root, pid)).count();
                assert!(within <= 1, "{pid} is recorded {within} times in {}", case());
                if playing.contains(&pid) && pid != own {
                    assert_eq!(within == 0, plan.skipped.contains(&pid), "{pid} in {}", case());
                }
            }
            assert!(!roots.contains(&own) && !plan.skipped.contains(&own), "{}", case());
            for &root in &plan.background {
                assert!(!discord.iter().any(|&pid| tree.contains(root, pid)), "Discord in the background in {}", case());
            }
            for &root in plan.discord.iter().chain(&plan.background) {
                assert!(!tree.contains(root, own) && !game.iter().any(|&pid| tree.contains(root, pid)), "{root} in {}", case());
            }
        }
    }
}
