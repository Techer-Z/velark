//! The card "Private network (virtual LAN)": what LogMeIn Hamachi does, by way of velark-lan.
//! It runs apart from the calls, with a runtime of its own.
use crate::{
    app::{AMBER, CARD, GREEN, QUIET, RED},
    engine::Wake,
    settings::Settings,
};
use eframe::egui::{self, CollapsingHeader, Frame, RichText, TextEdit, Ui};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Duration,
};
use tokio::{runtime::Runtime, task::JoinHandle};
use velark_lan::{
    Event, HostSettings, Network, Options, PublicKey, Route, STUN_SERVERS, Subnets, invite::Invite,
    reach,
};

/// Makes the adapter of a network and attaches it. Tests put one in memory in its place.
type Attach = Arc<dyn Fn(&Network, bool) -> io::Result<()> + Send + Sync>;

fn system_adapter(network: &Network, lan_games: bool) -> io::Result<()> {
    network.attach(velark_lan::tun::open(network.address(), lan_games)?);
    Ok(())
}

/// What is missing when there is no adapter, in plain words.
fn without_adapter(e: &io::Error) -> String {
    let why = match e.kind() {
        io::ErrorKind::PermissionDenied if cfg!(windows) => {
            "Velark was not run as administrator".to_owned()
        }
        io::ErrorKind::PermissionDenied => {
            "Velark may not make network adapters, which takes CAP_NET_ADMIN".to_owned()
        }
        _ if cfg!(windows) && e.kind() != io::ErrorKind::NotFound => {
            format!("{e}. Making one takes running Velark as administrator")
        }
        _ => e.to_string(),
    };
    format!(
        "There is no network adapter: {why}. Everything else works, such as seeing who is \
         online, but games and programs cannot use this network yet."
    )
}

/// What comes from the tasks of the runtime.
enum News {
    /// The network is there, with why it has no adapter if so.
    Opened(Box<io::Result<(Network, Option<String>)>>),
    Event(Event),
    /// Whether the host has heard that we left.
    Left(bool),
}

struct One {
    number: u64,
    folder: PathBuf,
    name: String,
    state: State,
    /// What to tell about it, the latest thing only.
    note: Option<String>,
    /// Who waits to be let in.
    waiting: Vec<(PublicKey, String)>,
    new_password: String,
    knock: String,
    /// The code to send the host, when it does not get through by itself.
    code: Option<String>,
}

enum State {
    Opening(JoinHandle<()>),
    Open(Network, Option<String>),
    Leaving,
}

/// What it takes to open a network.
enum Open {
    Create(HostSettings),
    Join(Invite),
    Resume { hosting: bool, leaving: bool },
}

#[derive(Default)]
struct Form {
    your_name: String,
    network: String,
    password: String,
    approve: bool,
    invite: String,
    map_port: bool,
    door: bool,
}

pub struct Networks {
    /// Where each network has a directory.
    folder: PathBuf,
    wake: Wake,
    subnets: Subnets,
    all: Vec<One>,
    next: u64,
    news: mpsc::Receiver<(u64, News)>,
    tell: mpsc::Sender<(u64, News)>,
    form: Form,
    /// Why the last thing asked for did not happen.
    trouble: Option<String>,
    attach: Attach,
    /// Where to listen: tests stay on this computer.
    ip: IpAddr,
    /// Last, so that it goes after the networks.
    runtime: Option<Runtime>,
}

impl Networks {
    /// The networks kept under `folder` are online again at once, unless left offline.
    /// `wake` is called when there is something new to draw.
    pub fn new(folder: &Path, wake: Wake) -> Self {
        let ip = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
        Self::with(folder, wake, ip, Arc::new(system_adapter))
    }

    fn with(folder: &Path, wake: Wake, ip: IpAddr, attach: Attach) -> Self {
        let (tell, news) = mpsc::channel();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build();
        let mut all = Self {
            form: Form {
                your_name: Settings::load(folder).name,
                ..Form::default()
            },
            folder: folder.join("lan"),
            wake,
            subnets: Subnets::default(),
            all: Vec::new(),
            next: 0,
            news,
            tell,
            trouble: None,
            attach,
            ip,
            runtime: match runtime {
                Ok(runtime) => Some(runtime),
                Err(e) => {
                    eprintln!("no virtual LAN: {e}");
                    None
                }
            },
        };
        match velark_lan::networks(&all.folder) {
            Ok(kept) => {
                for (folder, kept) in kept {
                    match kept {
                        Ok(kept) => {
                            let how = Open::Resume {
                                hosting: kept.hosting,
                                leaving: kept.leaving,
                            };
                            all.open(folder, kept.network, how);
                        }
                        Err(e) => all.trouble = Some(format!("A kept network is not used: {e}")),
                    }
                }
            }
            Err(e) => all.trouble = Some(format!("Your networks could not be read: {e}")),
        }
        all
    }

    fn options(&self, folder: &Path, hosting: bool, fresh: bool) -> Options {
        // The port friends may have forwarded, if it is free. A kept one is taken again.
        let free = |port| std::net::UdpSocket::bind((self.ip, port)).is_ok();
        let port = match hosting && fresh && !self.ip.is_loopback() && free(7700) {
            true => 7700,
            false => 0,
        };
        // Chosen when the network was made or joined, and kept with it.
        let chosen = |file| folder.join(file).exists();
        Options {
            bind: SocketAddr::new(self.ip, port),
            // A member who comes back keeps the name of before.
            name: match hosting || fresh {
                true => self.form.your_name.trim().to_owned(),
                false => String::new(),
            },
            state: Some(folder.to_owned()),
            subnets: self.subnets.clone(),
            map_port: chosen("map-port").then(|| Arc::new(reach::Router) as Arc<dyn reach::Mapper>),
            door: chosen("door").then(|| STUN_SERVERS.map(str::to_owned).to_vec()),
            ..Options::default()
        }
    }

    fn open(&mut self, folder: PathBuf, name: String, how: Open) {
        let Some(runtime) = &self.runtime else { return };
        let number = self.next;
        self.next += 1;
        let mut options = match how {
            Open::Create(_) => self.options(&folder, true, true),
            Open::Join(_) => self.options(&folder, false, true),
            Open::Resume { hosting, .. } => self.options(&folder, hosting, false),
        };
        let (happens, mut events) = tokio::sync::mpsc::channel(64);
        options.events = Some(happens);
        let (tell, wake) = (self.tell.clone(), self.wake.clone());
        runtime.spawn(async move {
            while let Some(event) = events.recv().await {
                let _ = tell.send((number, News::Event(event)));
                wake();
            }
        });
        let (tell, wake) = (self.tell.clone(), self.wake.clone());
        let attach = self.attach.clone();
        let lan_games = velark_lan::lan_games(&self.folder);
        let task = runtime.spawn(async move {
            let network = match how {
                Open::Create(settings) => Network::create(options, settings).await,
                Open::Join(invite) => Network::join(options, &invite, None).await,
                Open::Resume { leaving, .. } => match Network::resume(options).await {
                    Ok(network) if leaving => {
                        let told = network.leave().await;
                        let _ = tell.send((number, News::Left(told)));
                        wake();
                        return;
                    }
                    other => other,
                },
            };
            // Making an adapter runs programs of the system, which takes a moment.
            let opened = match network {
                Ok(network) => tokio::task::spawn_blocking(move || {
                    let without = attach(&network, lan_games).err();
                    (network, without.as_ref().map(without_adapter))
                })
                .await
                .map_err(io::Error::other),
                Err(e) => Err(e),
            };
            let _ = tell.send((number, News::Opened(Box::new(opened))));
            wake();
        });
        self.all.push(One {
            number,
            folder,
            name,
            state: State::Opening(task),
            note: None,
            waiting: Vec::new(),
            new_password: String::new(),
            knock: String::new(),
            code: None,
        });
    }

    /// Make or join a network, in a directory of its own.
    fn add(&mut self, how: Open, name: String) {
        let folder = velark_lan::new_network(&self.folder).and_then(|folder| {
            for (chosen, file) in [(self.form.map_port, "map-port"), (self.form.door, "door")] {
                if chosen {
                    std::fs::write(folder.join(file), "")?;
                }
            }
            Ok(folder)
        });
        match folder {
            Ok(folder) => self.open(folder, name, how),
            Err(e) => self.trouble = Some(format!("It could not be kept: {e}")),
        }
    }

    /// Take in what the tasks have said.
    fn hear(&mut self) {
        while let Ok((number, news)) = self.news.try_recv() {
            let Some(at) = self.all.iter().position(|o| o.number == number) else {
                continue;
            };
            let one = &mut self.all[at];
            match news {
                News::Opened(opened) => match *opened {
                    Ok((network, without)) => {
                        one.code = None;
                        one.note = None;
                        one.state = State::Open(network, without);
                    }
                    Err(e) => {
                        self.trouble = Some(format!("{}: {e}", one.name));
                        let folder = self.all.remove(at).folder;
                        forget_if_empty(&folder);
                    }
                },
                News::Event(event) => self.happened(at, event),
                News::Left(told) => {
                    if !told {
                        self.trouble = Some(format!(
                            "The host of {} has not heard that you left. It is told next time.",
                            one.name
                        ));
                    }
                    let folder = self.all.remove(at).folder;
                    forget_if_empty(&folder);
                }
            }
        }
    }

    fn happened(&mut self, at: usize, event: Event) {
        let one = &mut self.all[at];
        match event {
            Event::JoinRequest { key, name } => {
                one.waiting.retain(|(k, _)| *k != key);
                one.waiting.push((key, name));
            }
            Event::Waiting => one.note = Some("Waiting for the host to let you in.".into()),
            Event::Code(code) => one.code = Some(code),
            Event::PortOpen(at) => one.note = Some(format!("Your router forwards a port: {at}")),
            Event::PortFailed(why) => {
                one.note = Some(format!("Your router did not forward the port: {why}"));
            }
            Event::DoorUseless => {
                one.note = Some("A knock code cannot work with your router.".into());
            }
            Event::Removed { .. } | Event::Refused(_) => {
                // While joining, the task says why itself.
                if matches!(one.state, State::Open(..)) {
                    self.trouble = Some(format!("The host of {} has put you out.", one.name));
                    let folder = self.all.remove(at).folder;
                    forget_if_empty(&folder);
                }
            }
            // The members show the rest.
            _ => {}
        }
    }

    /// How many ask to be let in.
    pub fn waiting(&mut self) -> usize {
        self.hear();
        self.all.iter().map(|o| o.waiting.len()).sum()
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let waiting = self.waiting();
        Frame::new()
            .fill(CARD)
            .corner_radius(10)
            .inner_margin(14)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let title = match waiting {
                    0 => "Private network (virtual LAN)".to_owned(),
                    n => format!("Private network (virtual LAN): {n} waiting to join"),
                };
                CollapsingHeader::new(RichText::new(title).strong())
                    .id_salt("lan")
                    .show(ui, |ui| self.inside(ui));
            });
        ui.add_space(4.0);
    }

    fn inside(&mut self, ui: &mut Ui) {
        ui.label(
            RichText::new(
                "Games and programs of your friends and yours see each other as if you were in \
                 one house.",
            )
            .color(QUIET),
        );
        if let Some(trouble) = &self.trouble {
            ui.colored_label(RED, trouble);
        }
        let mut gone = None;
        for (at, one) in self.all.iter_mut().enumerate() {
            ui.separator();
            ui.push_id(one.number, |ui| {
                if show_one(ui, one) {
                    gone = Some(at);
                }
            });
        }
        if let Some(at) = gone {
            self.leave(at);
        }
        if !self.all.is_empty() {
            // Round trips and who is there change without anything happening here.
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        ui.separator();
        self.forms(ui);
    }

    /// Leave a network, or give up joining one.
    fn leave(&mut self, at: usize) {
        let Some(runtime) = &self.runtime else { return };
        let number = self.all[at].number;
        match std::mem::replace(&mut self.all[at].state, State::Leaving) {
            State::Open(network, _) => {
                let (tell, wake) = (self.tell.clone(), self.wake.clone());
                runtime.spawn(async move {
                    let told = network.leave().await;
                    let _ = tell.send((number, News::Left(told)));
                    wake();
                });
            }
            State::Opening(task) => {
                task.abort();
                let folder = self.all.remove(at).folder;
                forget_if_empty(&folder);
            }
            State::Leaving => {}
        }
    }

    fn forms(&mut self, ui: &mut Ui) {
        let line = |ui: &mut Ui, label: &str, text: &mut String, secret: bool| {
            ui.horizontal(|ui| {
                let label = ui.label(label);
                let edit = TextEdit::singleline(text).password(secret);
                ui.add(edit).labelled_by(label.id);
            });
        };
        line(ui, "Your name", &mut self.form.your_name, false);
        ui.checkbox(
            &mut self.form.map_port,
            "Ask my router to open a port, while the network is online",
        );
        ui.checkbox(
            &mut self.form.door,
            "Use a knock code if that does not work (asks Google, Cloudflare and Nextcloud \
             which address you have)",
        );
        let mut games = velark_lan::lan_games(&self.folder);
        let text = "LAN games find each other (Windows: their broadcasts no longer reach your \
                    own LAN; from the next start)";
        if cfg!(windows)
            && ui.checkbox(&mut games, text).changed()
            && let Err(e) = velark_lan::set_lan_games(&self.folder, games)
        {
            self.trouble = Some(format!("That could not be kept: {e}"));
        }
        let named = !self.form.your_name.trim().is_empty();

        ui.add_space(6.0);
        ui.label(RichText::new("Join a network").strong());
        line(ui, "Invite", &mut self.form.invite, true);
        let invite = self.form.invite.parse::<Invite>().ok();
        if invite.is_none() && !self.form.invite.trim().is_empty() {
            ui.colored_label(AMBER, "This is not a whole invite.");
        }
        let join = ui.add_enabled(named && invite.is_some(), egui::Button::new("Join"));
        if join.clicked()
            && let Some(invite) = invite
        {
            self.trouble = None;
            self.form.invite.clear();
            self.add(Open::Join(invite), "the network".into());
        }

        ui.add_space(6.0);
        ui.label(RichText::new("Create a network").strong());
        line(ui, "Network name", &mut self.form.network, false);
        line(ui, "Password", &mut self.form.password, true);
        ui.label(RichText::new("Left empty, one is made up.").color(QUIET));
        ui.checkbox(&mut self.form.approve, "Ask me before anybody new gets in");
        let ready = named && !self.form.network.trim().is_empty();
        let create = ui.add_enabled(ready, egui::Button::new("Create"));
        if create.clicked() {
            self.trouble = None;
            let name = self.form.network.trim().to_owned();
            let password = std::mem::take(&mut self.form.password);
            let settings = HostSettings {
                network: name.clone(),
                password: (!password.is_empty()).then_some(password),
                approve: self.form.approve,
                ..HostSettings::default()
            };
            self.add(Open::Create(settings), name);
            self.form.network.clear();
        }
    }
}

impl Drop for Networks {
    /// Say goodbye, so that others see us go and the router closes the port.
    fn drop(&mut self) {
        let Some(runtime) = self.runtime.take() else {
            return;
        };
        let going: Vec<_> = self
            .all
            .drain(..)
            .filter_map(|one| match one.state {
                State::Open(network, _) => Some(runtime.spawn(network.shutdown())),
                State::Opening(task) => {
                    task.abort();
                    None
                }
                State::Leaving => None,
            })
            .collect();
        runtime.block_on(async {
            let all = async {
                for one in going {
                    let _ = one.await;
                }
            };
            // The window must close even if a router does not answer.
            let _ = tokio::time::timeout(Duration::from_secs(3), all).await;
        });
        runtime.shutdown_background();
    }
}

/// A directory of a network that never came to be is of no use.
fn forget_if_empty(folder: &Path) {
    if velark_lan::kept(folder).is_ok_and(|k| k.is_none()) {
        let _ = std::fs::remove_dir_all(folder);
    }
}

fn copy_button(ui: &mut Ui, what: &str, text: impl FnOnce() -> String) {
    if ui.button(what).clicked() {
        ui.ctx().copy_text(text());
    }
}

/// One network. True if the user wants to be rid of it.
fn show_one(ui: &mut Ui, one: &mut One) -> bool {
    let (network, without) = match &one.state {
        State::Open(network, without) => (network, without),
        State::Opening(_) => {
            ui.label(format!("Connecting to {}…", one.name));
            if let Some(note) = &one.note {
                ui.colored_label(AMBER, note);
            }
            code(ui, one.code.as_deref());
            return ui.button("Cancel").clicked();
        }
        State::Leaving => {
            ui.label(format!("Leaving {}…", one.name));
            return false;
        }
    };
    let status = network.status();
    if !status.network.is_empty() {
        one.name.clone_from(&status.network);
    }
    let hosting = status.invite.is_some();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&one.name).strong());
        ui.label(format!("Your address: {}", network.address()));
        copy_button(ui, "Copy my address", || network.address().to_string());
    });
    let mut online = status.online;
    if ui.checkbox(&mut online, "Online").changed() {
        network.set_online(online);
    }
    if status.online && !status.connected {
        ui.colored_label(AMBER, "The host is not reached. Trying again.");
    }
    if let Some(without) = without {
        ui.colored_label(AMBER, without);
    }
    if let Some(note) = &one.note {
        ui.label(RichText::new(note).color(QUIET));
    }
    code(ui, one.code.as_deref().filter(|_| !status.connected));

    let mut answered = None;
    for (key, name) in &one.waiting {
        ui.horizontal(|ui| {
            ui.colored_label(AMBER, format!("{name} asks to join."));
            if ui.button("Approve").clicked() {
                network.approve(*key);
                answered = Some(*key);
            }
            if ui.button("Deny").clicked() {
                network.deny(*key);
                answered = Some(*key);
            }
        });
    }
    one.waiting.retain(|(key, _)| Some(*key) != answered);

    if status.members.is_empty() {
        ui.label(RichText::new("Nobody else is in it yet.").color(QUIET));
    }
    for member in &status.members {
        ui.horizontal_wrapped(|ui| {
            let (color, how) = match member.route {
                Route::Offline => (QUIET, "offline".to_owned()),
                Route::Direct => (GREEN, "online, direct".to_owned()),
                Route::Relayed => (GREEN, "online, relayed by the host".to_owned()),
            };
            ui.label(&member.name);
            ui.monospace(member.address.to_string());
            copy_button(ui, "Copy", || member.address.to_string());
            let trip = member.round_trip.filter(|_| member.route != Route::Offline);
            let trip = trip.map_or(String::new(), |t| {
                format!(", {:.0} ms", t.as_secs_f64() * 1e3)
            });
            ui.colored_label(color, how + &trip);
            if hosting {
                if ui.button("Kick").clicked() {
                    network.kick(member.key);
                }
                if ui.button("Ban").clicked() {
                    network.ban(member.key);
                }
            }
        });
    }
    for who in &status.distrusted {
        ui.colored_label(
            RED,
            format!(
                "{} has another key than before. Either they installed anew, or the host put \
                 somebody in their place. Ask them.",
                who.name
            ),
        );
        if ui
            .button(format!("It is {}, trust them", who.name))
            .clicked()
        {
            network.trust(&who.name);
        }
    }

    if let Some(invite) = &status.invite {
        ui.horizontal_wrapped(|ui| {
            copy_button(ui, "Copy invite", || invite.to_string());
            ui.label(RichText::new("It holds the password: for friends only.").color(QUIET));
        });
        let mut locked = status.locked;
        if ui
            .checkbox(&mut locked, "Locked: nobody new gets in")
            .changed()
        {
            network.lock(locked);
        }
        ui.horizontal(|ui| {
            let label = ui.label("New password");
            let edit = TextEdit::singleline(&mut one.new_password)
                .password(true)
                .char_limit(64)
                .desired_width(160.0);
            ui.add(edit).labelled_by(label.id);
            let ready = !one.new_password.is_empty();
            if ui.add_enabled(ready, egui::Button::new("Change")).clicked() {
                network.set_password(&one.new_password);
                one.new_password.clear();
                one.note = Some("The password is changed. Send new invites.".into());
            }
        });
        if one.folder.join("door").exists() {
            ui.horizontal(|ui| {
                let label = ui.label("A friend's code");
                let edit = TextEdit::singleline(&mut one.knock).desired_width(160.0);
                ui.add(edit).labelled_by(label.id);
                if ui.button("Knock").clicked() {
                    one.note = Some(match network.knock(&one.knock) {
                        Ok(()) => "Knocking.".into(),
                        Err(e) => e.to_string(),
                    });
                }
            });
        }
    }
    // A host keeps its network: offline is how to close it for a while.
    !hosting && ui.button("Leave").clicked()
}

fn code(ui: &mut Ui, code: Option<&str>) {
    if let Some(code) = code {
        ui.label("If nothing happens, send the host this code:");
        ui.horizontal_wrapped(|ui| {
            ui.monospace(code);
            copy_button(ui, "Copy code", || code.to_owned());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::fresh_folder;
    use egui_kittest::{Harness, kittest::Queryable};
    use std::{sync::Mutex, thread::sleep};
    use velark_lan::device;

    type Panel = Harness<'static, Networks>;

    /// A panel on loopback with adapters in memory, unfolded.
    fn panel(folder: &Path, name: &str, fail: bool) -> Panel {
        let taps = Mutex::new(Vec::new());
        let attach: Attach = Arc::new(move |network: &Network, _| {
            if fail {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let (memory, tap) = device::memory(16);
            network.attach(memory);
            taps.lock().unwrap().push(tap);
            Ok(())
        });
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let mut networks = Networks::with(folder, Arc::new(|| {}), ip, attach);
        networks.form.your_name = name.into();
        let mut panel = Harness::builder()
            .with_size([860.0, 1400.0])
            .allow_missing_glyphs()
            .build_ui_state(|ui, networks: &mut Networks| networks.show(ui), networks);
        panel.run_steps(2);
        panel.get_by_label("Private network (virtual LAN)").click();
        panel.run_steps(8);
        panel
    }
    #[track_caller]
    fn wait(panels: &mut [&mut Panel], what: &str) {
        for _ in 0..1000 {
            for panel in &mut *panels {
                panel.run_steps(1);
            }
            if panels[0].query_by_label_contains(what).is_some() {
                // Once more, so that what appeared can be clicked.
                panels[0].run_steps(2);
                return;
            }
            sleep(Duration::from_millis(10));
        }
        panic!("never showed: {what}");
    }
    fn click(panel: &mut Panel, label: &str) {
        panel.get_by_label(label).click();
        panel.run_steps(2);
    }
    fn invite(panel: &Panel) -> String {
        let State::Open(network, _) = &panel.state().all[0].state else {
            panic!("not open")
        };
        network.invite().unwrap().to_string()
    }

    #[test]
    fn a_network_is_made_joined_approved_and_left() {
        let (first, second) = (fresh_folder("lan-host"), fresh_folder("lan-member"));
        let mut ann = panel(&first, "ann", false);
        ann.state_mut().form.network = "the usual".into();
        ann.state_mut().form.approve = true;
        ann.run_steps(2);
        click(&mut ann, "Create");
        wait(&mut [&mut ann], "Nobody else is in it yet.");

        let mut ben = panel(&second, "ben", false);
        ben.state_mut().form.invite = invite(&ann);
        ben.run_steps(2);
        click(&mut ben, "Join");
        wait(&mut [&mut ann, &mut ben], "ben asks to join.");
        click(&mut ann, "Approve");
        wait(&mut [&mut ben, &mut ann], "online, ");
        wait(&mut [&mut ann, &mut ben], "online, ");

        // Offline is seen by the other, and kept over a restart.
        click(&mut ben, "Online");
        wait(&mut [&mut ann, &mut ben], "offline");
        drop(ben);
        let mut ben = panel(&second, "ben", false);
        // Its name is there while it still connects, the box only afterwards.
        wait(&mut [&mut ben, &mut ann], "Online");
        assert!(ben.query_by_label_contains("the usual").is_some());
        assert!(ann.query_by_label_contains("offline").is_some());
        click(&mut ben, "Online");
        wait(&mut [&mut ann, &mut ben], "online, ");
        // The list of members moves the button, so not before it is there.
        wait(&mut [&mut ben, &mut ann], "online, ");

        click(&mut ben, "Leave");
        wait(&mut [&mut ann, &mut ben], "Nobody else is in it yet.");
        for _ in 0..500 {
            ben.run_steps(1);
            if ben.state().all.is_empty() {
                break;
            }
            sleep(Duration::from_millis(10));
        }
        assert!(
            velark_lan::networks(&second.join("lan"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn without_an_adapter_it_says_what_is_missing() {
        let mut ann = panel(&fresh_folder("lan-none"), "ann", true);
        ann.state_mut().form.network = "us".into();
        ann.run_steps(2);
        click(&mut ann, "Create");
        wait(&mut [&mut ann], "There is no network adapter:");
        let what = if cfg!(windows) {
            "administrator"
        } else {
            "CAP_NET_ADMIN"
        };
        assert!(ann.query_by_label_contains(what).is_some());
        assert!(ann.query_by_label("Copy invite").is_some());
    }
}
