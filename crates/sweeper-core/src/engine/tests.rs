//! Engine behavior driven through the internal dispatch API (most without real connections), the remote
//! API, and the full pipeline against a fake NNTP server with real par2 and 7-Zip.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use sweeper_testkit::{FakeHttpServer, FakeNntpServer, TestRelease, find_tool, random_data, shell, temp_dir, wait_for};
use uuid::Uuid;

use super::*;
use crate::model::ArticleState;
use crate::settings::{DownloadGroup, ServerConfig};

fn make_engine(name: &str, servers: Vec<ServerConfig>) -> (Engine, PathBuf) {
    let root = temp_dir(name);
    let engine = Engine::with_memory_credentials(root.join("support"));
    let mut settings = EngineSettings {
        download_folder: root.join("incomplete"),
        completed_folder: root.join("complete"),
        prevent_sleep_while_downloading: false,
        servers,
        ..Default::default()
    };
    settings.remote_control_enabled = false;
    engine.set_settings(settings);
    (engine, root)
}

/// Servers pointing at a closed port: workers fail to connect and stay out of the way.
fn server(backup: bool) -> ServerConfig {
    ServerConfig { host: "127.0.0.1".into(), port: 9, use_tls: false, connections: 1, is_backup: backup, ..Default::default() }
}

fn nzb(files: &[(&str, usize)]) -> Vec<u8> {
    let mut xml = String::from(r#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">"#);
    for (i, (name, parts)) in files.iter().enumerate() {
        xml += &format!(r#"<file poster="p" date="1700000000" subject="&quot;{name}&quot; yEnc"><groups><group>a.b</group></groups><segments>"#);
        for p in 1..=*parts {
            xml += &format!(r#"<segment bytes="1000" number="{p}">f{i}p{p}@test</segment>"#);
        }
        xml += "</segments></file>";
    }
    (xml + "</nzb>").into_bytes()
}

fn add(engine: &Engine, files: &[(&str, usize)], file_name: &str) -> Uuid {
    engine.add_nzb_data(&nzb(files), file_name, AddOptions::default()).unwrap()
}

fn job(engine: &Engine, id: Uuid) -> Job {
    engine.inspect(|jobs| jobs.iter().find(|j| j.id == id).cloned()).expect("job exists")
}

fn claim(engine: &Engine, server: Uuid) -> Option<ArticleTicket> {
    engine.mutate(|st| st.claim(server))
}

fn complete(engine: &Engine, ticket: &ArticleTicket, outcome: ArticleOutcome, bytes: i64) {
    engine.mutate(|st| st.complete(ticket, outcome, bytes));
}

fn decoded(name: &str, intact: bool) -> ArticleOutcome {
    ArticleOutcome::Decoded { name: name.into(), intact }
}

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn every_article_missing_is_badly_encoded_even_with_skipped_volumes() {
    let primary = server(false);
    let (engine, _) = make_engine("badly_encoded", vec![primary.clone()]);
    let id = add(&engine, &[("a.rar", 2), ("a.par2", 1), ("a.vol0+1.par2", 1)], "a.nzb");
    while let Some(ticket) = claim(&engine, primary.id) {
        complete(&engine, &ticket, ArticleOutcome::Missing, 0);
    }
    assert!(wait_for(WAIT, || !job(&engine, id).state.is_download_phase()));
    assert_eq!(job(&engine, id).state, JobState::BadlyEncoded);
}

#[test]
fn resuming_a_badly_encoded_job_retries_its_articles() {
    let primary = server(false);
    let (engine, _) = make_engine("resume_badly_encoded", vec![primary.clone()]);
    let id = add(&engine, &[("a.bin", 2)], "a.nzb");
    while let Some(ticket) = claim(&engine, primary.id) {
        complete(&engine, &ticket, ArticleOutcome::Missing, 0);
    }
    assert!(wait_for(WAIT, || job(&engine, id).state == JobState::BadlyEncoded));
    engine.resume(id);
    let j = job(&engine, id);
    assert_eq!(j.state, JobState::Queued);
    assert_eq!(j.failed_article_count, 0);
    assert_eq!(j.downloaded_bytes(), 0);
    assert!(!j.files[0].is_complete);
    assert_eq!(claim(&engine, primary.id).unwrap().index, 0);
}

#[test]
fn scheduler_pause_does_not_count_as_downloading() {
    let primary = server(false);
    let (engine, _) = make_engine("scheduler_pause", vec![primary.clone()]);
    add(&engine, &[("a.bin", 2)], "a.nzb");
    claim(&engine, primary.id).unwrap();
    assert!(engine.snapshot().is_downloading);
    engine.update_settings(|s| {
        s.scheduler.enabled = true;
        s.scheduler.weekdays = (1..=7).collect();
        s.scheduler.from_minutes = 0;
        s.scheduler.to_minutes = 24 * 60;
    });
    assert!(!engine.snapshot().is_downloading); // nothing moves, so the computer may sleep
}

#[test]
fn only_through_a_vpn_holds_downloads_while_it_is_not_connected() {
    let primary = server(false);
    let (engine, _) = make_engine("vpn_only", vec![primary.clone()]);
    add(&engine, &[("a.bin", 2)], "a.nzb");
    engine.update_settings(|s| {
        s.vpn_only = true;
        s.vpn_interface = "no-such-vpn0".into();
    });
    // Before any check: nothing may go out.
    assert!(claim(&engine, primary.id).is_none());
    engine.start();
    assert!(wait_for(WAIT, || engine.snapshot().vpn.state == VpnState::Blocked));
    assert!(engine.snapshot().vpn.summary.contains("no-such-vpn0"));
    assert!(claim(&engine, primary.id).is_none());
    assert!(!engine.snapshot().is_downloading);
    let refused = engine.test_connection_blocking(primary.clone(), String::new()).unwrap_err();
    assert!(refused.contains("no-such-vpn0"), "{refused}");

    engine.update_settings(|s| s.vpn_only = false);
    assert!(wait_for(WAIT, || engine.snapshot().vpn.state == VpnState::Off));
    assert!(claim(&engine, primary.id).is_some());
    engine.stop();
}

#[test]
fn the_vpn_check_reports_where_servers_are_reached() {
    let (engine, _) = make_engine("vpn_check", vec![server(false)]);
    engine.update_settings(|s| s.vpn_check = true);
    engine.start();
    // 127.0.0.1 is reached over the loopback, which is no VPN.
    assert!(wait_for(WAIT, || engine.snapshot().vpn.state == VpnState::Exposed));
    assert_eq!(engine.snapshot().vpn.details.len(), 1);
    engine.update_settings(|s| s.vpn_check = false);
    assert!(wait_for(WAIT, || engine.snapshot().vpn.state == VpnState::Off));
    engine.stop();
}

#[test]
fn article_waiting_for_disabled_backup_fails() {
    let primary = server(false);
    let backup = server(true);
    let (engine, _) = make_engine("disabled_backup", vec![primary.clone(), backup]);
    let id = add(&engine, &[("a.bin", 1)], "a.nzb");
    let ticket = claim(&engine, primary.id).unwrap();
    complete(&engine, &ticket, ArticleOutcome::Missing, 0);
    assert_eq!(job(&engine, id).files[0].articles[0].state, ArticleState::Queued); // waiting for the backup

    engine.update_settings(|s| s.servers[1].enabled = false);
    assert!(claim(&engine, primary.id).is_none());
    assert_eq!(job(&engine, id).files[0].articles[0].state, ArticleState::Failed);
    assert!(wait_for(WAIT, || job(&engine, id).files[0].is_complete));
}

#[test]
fn backup_only_sees_articles_the_primary_missed() {
    let primary = server(false);
    let backup = server(true);
    let (engine, _) = make_engine("backup_only", vec![primary.clone(), backup.clone()]);
    add(&engine, &[("a.bin", 3)], "a.nzb");
    assert!(claim(&engine, backup.id).is_none());
    let first = claim(&engine, primary.id).unwrap();
    complete(&engine, &first, ArticleOutcome::Missing, 0);
    let retry = claim(&engine, backup.id).unwrap();
    assert_eq!(retry.index, first.index);
    assert!(claim(&engine, backup.id).is_none());
}

#[test]
fn settled_files_are_finalized_after_restart() {
    let primary = server(false);
    let (engine, root) = make_engine("finalize_after_restart", vec![primary]);
    engine.start();
    let id = engine.add_nzb_data(&nzb(&[("a.bin", 2)]), "a.nzb", AddOptions { paused: Some(true), ..Default::default() }).unwrap();
    // Simulate quitting after the last article landed but before the file was finalized.
    engine.mutate(|st| {
        for a in &mut st.job_mut(id).unwrap().files[0].articles {
            a.state = ArticleState::Done;
        }
        st.mark_dirty();
    });
    engine.stop();
    drop(engine);

    let restarted = Engine::with_memory_credentials(root.join("support"));
    restarted.start();
    assert!(wait_for(WAIT, || restarted.inspect(|jobs| jobs[0].files[0].is_complete)));
    restarted.stop();
}

#[test]
fn settings_keep_their_api_key_across_launches() {
    let root = temp_dir("api_key");
    let first = Engine::with_memory_credentials(root.clone()).settings().remote_api_key;
    let second = Engine::with_memory_credentials(root).settings().remote_api_key;
    assert_eq!(first, second);
}

#[test]
fn api_ids_fit_int32() {
    let (engine, _) = make_engine("api_ids", vec![]);
    for i in 0..50 {
        let id = add(&engine, &[("a.bin", 1)], &format!("{i}.nzb"));
        let api = api_id(id);
        assert!((0..=i32::MAX as i64).contains(&api));
    }
}

#[test]
fn unskipping_is_refused_once_done() {
    let (engine, _) = make_engine("unskip_done", vec![]);
    let id = add(&engine, &[("a.rar", 1), ("a.par2", 1), ("a.vol0+1.par2", 1)], "a.nzb");
    engine.mutate(|st| st.job_mut(id).unwrap().state = JobState::Done);
    let volume = job(&engine, id).files.iter().find(|f| f.is_par2_volume()).unwrap().id;
    engine.set_skipped(id, volume, false);
    let j = job(&engine, id);
    assert!(j.file(volume).unwrap().is_skipped);
    assert_eq!(j.state, JobState::Done);
}

#[test]
fn same_title_gets_separate_folders() {
    let (engine, _) = make_engine("same_title", vec![]);
    let a = add(&engine, &[("a.bin", 1)], "Same.nzb");
    let b = add(&engine, &[("a.bin", 1)], "Same.nzb");
    assert_ne!(job(&engine, a).working_directory, job(&engine, b).working_directory);
}

#[test]
fn crc_mismatch_is_retried_on_the_backup() {
    let primary = server(false);
    let backup = server(true);
    let (engine, _) = make_engine("crc_retry", vec![primary.clone(), backup.clone()]);
    let id = add(&engine, &[("a.bin", 1)], "a.nzb");
    let first = claim(&engine, primary.id).unwrap();
    complete(&engine, &first, decoded("a.bin", false), 0);
    assert_eq!(job(&engine, id).files[0].articles[0].state, ArticleState::Queued);
    let retry = claim(&engine, backup.id).unwrap();
    complete(&engine, &retry, decoded("a.bin", true), 0);
    let j = job(&engine, id);
    assert_eq!(j.files[0].articles[0].state, ArticleState::Done);
    assert!(!j.files[0].crc_failed);
}

#[test]
fn crc_mismatch_is_kept_when_no_other_server_is_left() {
    let primary = server(false);
    let (engine, _) = make_engine("crc_kept", vec![primary.clone()]);
    let id = add(&engine, &[("a.bin", 1)], "a.nzb");
    let ticket = claim(&engine, primary.id).unwrap();
    complete(&engine, &ticket, decoded("a.bin", false), 0);
    // Damaged data beats no data: PAR2 can repair it.
    let j = job(&engine, id);
    assert_eq!(j.files[0].articles[0].state, ArticleState::Done);
    assert!(j.files[0].crc_failed);
}

#[test]
fn adding_from_a_url_that_fails_reports_the_http_status() {
    let (engine, _) = make_engine("url_status", vec![]);
    let http = FakeHttpServer::new(404, "<html>not found</html>");
    let url = format!("http://127.0.0.1:{}/x.nzb", http.port());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let error = rt.block_on(engine.add_nzb_url(&url, AddOptions::default())).unwrap_err();
    assert!(error.to_string().contains("404"), "{error}");
}

#[test]
fn readding_a_removed_job_gets_a_fresh_folder() {
    let (engine, _) = make_engine("readd", vec![]);
    let first = add(&engine, &[("a.bin", 1)], "Same.nzb");
    let first_dir = job(&engine, first).working_directory;
    engine.remove(first, true);
    let _ = std::fs::remove_dir_all(&first_dir);
    let second = add(&engine, &[("a.bin", 1)], "Same.nzb");
    assert_ne!(job(&engine, second).working_directory, first_dir);
}

#[test]
fn skipping_a_partly_downloaded_file_does_not_inflate_progress() {
    let primary = server(false);
    let (engine, _) = make_engine("skip_progress", vec![primary.clone()]);
    let id = add(&engine, &[("a.bin", 2), ("b.bin", 2)], "a.nzb");
    let ticket = claim(&engine, primary.id).unwrap();
    complete(&engine, &ticket, decoded("a.bin", true), 1000);
    let file = job(&engine, id).files[0].id;
    engine.set_skipped(id, file, true);
    let j = job(&engine, id);
    assert_eq!(j.total_bytes(), 2000);
    assert_eq!(j.downloaded_bytes(), 0);
    assert_eq!(j.progress(), 0.0);
}

#[test]
fn article_in_flight_when_the_last_server_is_removed_stays_queued() {
    let primary = server(false);
    let (engine, _) = make_engine("last_server_removed", vec![primary.clone()]);
    let id = add(&engine, &[("a.bin", 1)], "a.nzb");
    let ticket = claim(&engine, primary.id).unwrap();
    engine.update_settings(|s| s.servers.clear());
    complete(&engine, &ticket, ArticleOutcome::Missing, 0);
    let j = job(&engine, id);
    assert_eq!(j.files[0].articles[0].state, ArticleState::Queued);
    assert!(j.state.is_download_phase());
}

#[cfg(unix)]
#[test]
fn quitting_during_processing_does_not_fail_the_job() {
    use std::os::unix::fs::PermissionsExt;
    let primary = server(false);
    let (engine, root) = make_engine("quit_processing", vec![primary.clone()]);
    engine.update_settings(|s| s.smart_check = false);
    // A par2 that takes its time, so the engine stops mid-verification.
    let par2 = root.join("slow-par2");
    std::fs::write(&par2, "#!/bin/sh\nsleep 10\n").unwrap();
    std::fs::set_permissions(&par2, std::fs::Permissions::from_mode(0o755)).unwrap();
    engine.set_tools(ExternalTools { par2: Some(par2), ..Default::default() });
    let finished = Arc::new(Mutex::new(Vec::new()));
    let sink = finished.clone();
    engine.add_event_handler(move |e| sink.lock().push(format!("{e:?}")));
    engine.start();

    let id = add(&engine, &[("a.par2", 1)], "a.nzb");
    std::fs::write(job(&engine, id).working_directory.join("a.par2.partial"), "x").unwrap();
    // The real worker may grab the article first; it fails to connect, puts it back and backs off.
    let mut ticket = None;
    assert!(wait_for(WAIT, || {
        ticket = claim(&engine, primary.id);
        ticket.is_some()
    }));
    let ticket = ticket.unwrap();
    complete(&engine, &ticket, decoded("a.par2", true), 1);
    assert!(wait_for(WAIT, || job(&engine, id).state == JobState::Checking));
    engine.stop();
    std::thread::sleep(Duration::from_millis(500));
    assert!(!job(&engine, id).state.is_failure());
    assert!(finished.lock().is_empty());
}

#[test]
fn renaming_a_server_keeps_its_connections() {
    let primary = server(false);
    let (engine, _) = make_engine("rename_server", vec![primary.clone()]);
    engine.start();
    let generation = |engine: &Engine| engine.state.lock().pools.get(&primary.id).map(|p| p.generation);
    let before = generation(&engine).unwrap();
    engine.update_settings(|s| {
        s.servers[0].name = "Renamed".into();
        s.servers[0].is_backup = true;
    });
    std::thread::sleep(Duration::from_millis(600)); // past the settings debounce
    assert_eq!(generation(&engine), Some(before));
    engine.update_settings(|s| s.servers[0].connections = 2);
    std::thread::sleep(Duration::from_millis(600));
    assert_ne!(generation(&engine), Some(before));
    engine.stop();
}

#[test]
fn monthly_transfer_starts_over_each_month() {
    use chrono::TimeZone;
    let (engine, _) = make_engine("monthly", vec![]);
    let october = chrono::Local.with_ymd_and_hms(2026, 10, 31, 23, 0, 0).unwrap();
    engine.mutate(|st| {
        st.record_transfer(1000, october);
        st.record_transfer(500, october);
    });
    assert_eq!(engine.snapshot().transferred_this_month, 1500);
    engine.mutate(|st| st.record_transfer(0, october + chrono::Duration::hours(2)));
    assert_eq!(engine.snapshot().transferred_this_month, 0);
}

#[test]
fn monthly_transfer_survives_a_restart() {
    let (engine, root) = make_engine("monthly_restart", vec![]);
    engine.start();
    engine.mutate(|st| st.record_transfer(4096, chrono::Local::now()));
    engine.stop();
    drop(engine);
    let restarted = Engine::with_memory_credentials(root.join("support"));
    restarted.start();
    assert_eq!(restarted.snapshot().transferred_this_month, 4096);
    restarted.stop();
}

#[test]
fn categories_are_trimmed_and_listed_once() {
    let (engine, _) = make_engine("categories", vec![]);
    let a = add(&engine, &[("a.bin", 1)], "a.nzb");
    let b = add(&engine, &[("b.bin", 1)], "b.nzb");
    engine.set_category(a, Some(" TV Shows "));
    engine.set_category(b, Some("TV Shows"));
    assert_eq!(job(&engine, a).category.as_deref(), Some("TV Shows"));
    assert_eq!(engine.categories(), ["TV Shows"]);
    engine.set_category(b, Some("  "));
    assert_eq!(job(&engine, b).category, None);
}

fn tv_group(root: &Path) -> DownloadGroup {
    DownloadGroup {
        auto_assign: true,
        name_includes: r"/S\d+E\d+/".into(),
        name_excludes: "sample".into(),
        priority: JobPriority::High,
        cleanup: false,
        move_completed_to: Some(root.join("tv")),
        ..DownloadGroup::new("TV Shows")
    }
}

#[test]
fn added_nzbs_join_the_first_matching_group() {
    let (engine, root) = make_engine("groups_match", vec![]);
    let big = DownloadGroup { auto_assign: true, min_size_mb: Some(1), ..DownloadGroup::new("Big") };
    engine.update_settings(|s| s.groups = vec![tv_group(&root), big]);
    let episode = add(&engine, &[("a.mkv", 1)], "Show.S01E02.1080p.nzb");
    let excluded = add(&engine, &[("a.mkv", 1)], "Show.S01E02.sample.nzb");
    let large = add(&engine, &[("a.mkv", 1200)], "Movie.2024.nzb");
    let named = engine
        .add_nzb_data(&nzb(&[("a.mkv", 1)]), "Show.S01E03.nzb", AddOptions { category: Some("tv shows".into()), ..Default::default() })
        .unwrap();
    assert_eq!(job(&engine, episode).category.as_deref(), Some("TV Shows"));
    assert_eq!(job(&engine, episode).priority, JobPriority::High);
    assert_eq!(job(&engine, excluded).category, None);
    assert_eq!(job(&engine, large).category.as_deref(), Some("Big"));
    assert_eq!(job(&engine, named).category.as_deref(), Some("TV Shows")); // spelled like the group
}

#[test]
fn groups_set_the_completed_folder_and_cleanup() {
    let (engine, root) = make_engine("groups_folder", vec![]);
    let tv = tv_group(&root);
    engine.update_settings(|s| {
        s.move_to_completed = false;
        s.groups = vec![tv.clone()];
    });
    let episode = add(&engine, &[("a.mkv", 1)], "Show.S01E02.nzb");
    let other = add(&engine, &[("a.mkv", 1)], "Movie.nzb");
    let st = engine.state.lock();
    let (folder, settings) = st.processing_options(st.jobs.iter().position(|j| j.id == episode).unwrap());
    assert_eq!(Some(folder), tv.move_completed_to);
    assert!(settings.move_to_completed);
    assert!(!settings.cleanup_files);
    let (folder, settings) = st.processing_options(st.jobs.iter().position(|j| j.id == other).unwrap());
    assert_eq!(folder, st.settings.completed_folder);
    assert!(!settings.move_to_completed);
}

#[test]
fn jobs_follow_renamed_groups_and_leave_removed_ones() {
    let (engine, root) = make_engine("groups_rename", vec![]);
    let mut tv = tv_group(&root);
    let movies = DownloadGroup::new("Movies");
    engine.update_settings(|s| s.groups = vec![tv.clone(), movies]);
    let episode = add(&engine, &[("a.mkv", 1)], "Show.S01E02.nzb");
    let film = engine
        .add_nzb_data(&nzb(&[("a.mkv", 1)]), "Film.nzb", AddOptions { category: Some("Movies".into()), ..Default::default() })
        .unwrap();
    tv.name = "Series".into();
    engine.update_groups(vec![tv]);
    assert_eq!(job(&engine, episode).category.as_deref(), Some("Series"));
    assert_eq!(job(&engine, film).category, None);
    assert_eq!(engine.categories(), ["Series"]);
}

#[test]
fn resuming_a_job_with_nothing_to_download_does_not_stall_in_the_queue() {
    let (engine, _) = make_engine("nothing_to_download", vec![]);
    engine.update_settings(|s| s.skip_sample_files = true);
    let id = add(&engine, &[("movie-sample.mkv", 1), ("movie.mkv", 2)], "a.nzb");
    let file = job(&engine, id).files.iter().find(|f| f.name == "movie.mkv").unwrap().id;
    assert!(job(&engine, id).files.iter().find(|f| f.name == "movie-sample.mkv").unwrap().is_skipped);
    engine.set_skipped(id, file, true);
    assert_eq!(job(&engine, id).state, JobState::BadlyEncoded);
    engine.resume(id);
    assert_eq!(job(&engine, id).state, JobState::BadlyEncoded);
}

#[test]
fn the_main_file_is_downloaded_even_when_its_name_looks_like_a_sample() {
    let (engine, _) = make_engine("sample_main_file", vec![]);
    engine.update_settings(|s| s.skip_sample_files = true);
    let id = add(&engine, &[("Free.Sample.2026.mkv", 3), ("Free.Sample.2026.sample.mkv", 1)], "a.nzb");
    let skipped: Vec<(String, bool)> = job(&engine, id).files.iter().map(|f| (f.name.clone(), f.is_skipped)).collect();
    assert_eq!(skipped, [("Free.Sample.2026.mkv".to_string(), false), ("Free.Sample.2026.sample.mkv".to_string(), true)]);
}

#[test]
fn restarting_the_same_engine_does_not_list_jobs_twice() {
    let (engine, _) = make_engine("restart_same_engine", vec![]);
    engine.start();
    let id = add(&engine, &[("a.bin", 1)], "a.nzb");
    engine.stop();
    engine.start();
    assert_eq!(engine.inspect(|jobs| jobs.iter().filter(|j| j.id == id).count()), 1);
    engine.stop();
}

#[test]
fn yenc_names_differing_only_in_case_do_not_collide() {
    let primary = server(false);
    let (engine, _) = make_engine("yenc_case", vec![primary.clone()]);
    let id = add(&engine, &[("Movie.rar", 1), ("other.bin", 1)], "a.nzb");
    let other = job(&engine, id).files.iter().find(|f| f.name == "other.bin").unwrap().id;
    let tickets: Vec<ArticleTicket> = std::iter::from_fn(|| claim(&engine, primary.id)).collect();
    let ticket = tickets.iter().find(|t| t.file_id == other).unwrap();
    // On macOS and Windows "movie.rar" is the same file as "Movie.rar".
    complete(&engine, ticket, decoded("movie.rar", true), 1);
    assert_eq!(job(&engine, id).file(other).unwrap().name, "other.bin");
}

#[test]
fn an_nzb_category_only_picks_an_existing_group() {
    let (engine, root) = make_engine("nzb_category", vec![]);
    engine.update_groups(vec![tv_group(&root)]);
    let with_meta = |category: &str| {
        let xml = String::from_utf8(nzb(&[("a.mkv", 1)])).unwrap().replacen(
            r#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">"#,
            &format!(r#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><head><meta type="category">{category}</meta></head>"#),
            1,
        );
        engine.add_nzb_data(xml.as_bytes(), "a.nzb", AddOptions::default()).unwrap()
    };
    // An indexer's own category names no group here, so the download stays without one.
    assert_eq!(job(&engine, with_meta("Books - DE &gt; Mags")).category, None);
    assert_eq!(job(&engine, with_meta("tv shows")).category.as_deref(), Some("TV Shows"));
}

#[test]
fn a_done_job_lists_the_files_left_on_disk() {
    let (engine, root) = make_engine("done_files", vec![]);
    let id = add(&engine, &[("x.pdf", 1), ("x.nfo", 1), ("x.par2", 1), ("x.vol0+1.par2", 1)], "a.nzb");
    // Cleanup removed the NFO and PAR2s; what is left is listed with its size on disk, biggest first.
    let folder = root.join("complete").join("x");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("x.pdf"), vec![0u8; 3000]).unwrap();
    std::fs::write(folder.join("cover.webp"), vec![0u8; 200]).unwrap();
    engine.mutate(|st| {
        let job = st.jobs.iter_mut().find(|j| j.id == id).unwrap();
        job.state = JobState::Done;
        job.completed_path = Some(folder.clone());
    });
    let files: Vec<(String, i64)> = engine.job_files(id).into_iter().map(|f| (f.name, f.total_bytes)).collect();
    assert_eq!(files, [("x.pdf".to_string(), 3000), ("cover.webp".to_string(), 200)]);
}

#[test]
fn removing_a_done_job_with_its_files_deletes_what_it_left_in_completed() {
    let (engine, root) = make_engine("remove_done_files", vec![]);
    let done = |name: &str, path: PathBuf| {
        let id = add(&engine, &[("x.pdf", 1)], name);
        engine.mutate(|st| {
            let job = st.jobs.iter_mut().find(|j| j.id == id).unwrap();
            job.state = JobState::Done;
            job.completed_path = Some(path);
        });
        id
    };
    let folder = root.join("complete").join("x");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("x.pdf"), b"pdf").unwrap();
    let single = root.join("complete").join("y.pdf");
    std::fs::write(&single, b"pdf").unwrap();
    let kept = root.join("complete").join("kept.pdf");
    std::fs::write(&kept, b"pdf").unwrap();

    let (a, b, c, d) = (done("a.nzb", folder.clone()), done("b.nzb", single.clone()), done("c.nzb", kept.clone()), done("d.nzb", root.join("complete")));
    engine.remove(a, true);
    engine.remove(b, true);
    engine.remove(c, false);
    // A stored path that is the completed folder itself is never deleted.
    engine.remove(d, true);
    assert!(wait_for(WAIT, || !folder.exists() && !single.exists()));
    std::thread::sleep(Duration::from_millis(200));
    assert!(kept.exists());
    assert!(root.join("complete").is_dir());
}

#[test]
fn obfuscated_yenc_names_keep_the_subjects_real_name() {
    // As in the c't magazine post: real names in the subjects, random hex without extensions in the yEnc
    // headers. The subject's names are kept; adopting the random ones hid the .par2 index from
    // post-processing and left every file without an extension.
    let primary = server(false);
    let (engine, _) = make_engine("yenc_obfuscated", vec![primary.clone()]);
    let id = add(&engine, &[("ct Magazin - 2026-10-30.pdf", 1), ("Release.par2", 1), ("Real Show S01E02.mkv", 1)], "a.nzb");
    let tickets: Vec<ArticleTicket> = std::iter::from_fn(|| claim(&engine, primary.id)).collect();
    let name_of = |ticket: &ArticleTicket| job(&engine, id).file(ticket.file_id).unwrap().name.clone();
    for ticket in &tickets {
        let yenc = match name_of(ticket).as_str() {
            "ct Magazin - 2026-10-30.pdf" => "d89bc3cba679ac959c8fa66086503cf7c6daa31cc6",
            "Release.par2" => "b421275e4004cc9357935364756cd9e97bb834d61e",
            // A real yEnc name still wins over the subject's.
            _ => "Real.Show.S01E02.1080p.mkv",
        };
        complete(&engine, ticket, decoded(yenc, true), 1);
    }
    let mut names: Vec<String> = job(&engine, id).files.iter().map(|f| f.name.clone()).collect();
    names.sort();
    assert_eq!(names, ["Real.Show.S01E02.1080p.mkv", "Release.par2", "ct Magazin - 2026-10-30.pdf"]);
}

#[test]
fn yenc_names_are_adopted_unless_obfuscated() {
    use super::download::prefers_yenc_name;
    assert!(!prefers_yenc_name("b421275e4004cc9357935364756cd9e97bb834d61e", "Release.par2"));
    assert!(!prefers_yenc_name("d89bc3cba679ac959c8fa66086503cf7.pdf", "2026-10-30.pdf"));
    assert!(!prefers_yenc_name("noextension", "file.nfo"));
    assert!(prefers_yenc_name("Some Show S01E02.mkv", "S01E02.mkv"));
    assert!(prefers_yenc_name("movie.mkv", "description of the post"));
    assert!(!prefers_yenc_name("same.mkv", "same.mkv"));
}

#[test]
fn incremental_saves_survive_restarts() {
    let (first, root) = make_engine("incremental_restart", vec![]);
    first.start();
    let a = add(&first, &[("a.bin", 2)], "a.nzb");
    let b = add(&first, &[("b.bin", 2)], "b.nzb");
    first.stop();
    drop(first);

    // Loaded jobs are not rewritten; only the one that changes is.
    let second = Engine::with_memory_credentials(root.join("support"));
    second.start();
    second.pause(b);
    second.move_to_top(b);
    second.stop();
    drop(second);

    let third = Engine::with_memory_credentials(root.join("support"));
    third.start();
    let jobs = third.inspect(|jobs| jobs.iter().map(|j| (j.id, j.is_paused, j.total_article_count())).collect::<Vec<_>>());
    assert_eq!(jobs, [(b, true, 2), (a, false, 2)]);
    third.stop();
}

#[test]
fn idle_workers_and_no_op_changes_do_not_wake_frontends() {
    let primary = server(false);
    let (engine, _) = make_engine("quiet_snapshots", vec![primary.clone()]);
    let before = engine.snapshot();
    // A worker finding nothing to do.
    let version = engine.version();
    assert!(engine.mutate_if_changed(|st| st.claim_reporting_changes(primary.id)).is_none());
    assert_eq!(engine.version(), version);
    // A change that leaves everything shown as it was keeps the snapshot.
    engine.mutate(|st| st.mark_dirty());
    assert_eq!(engine.snapshot().version, before.version);
    // Settings are read besides the snapshot, so changing them counts.
    engine.update_settings(|s| s.speed_limit_kb += 1);
    let after_settings = engine.snapshot();
    assert_ne!(after_settings.version, before.version);
}

#[test]
fn file_details_alone_count_as_a_change() {
    let (primary, backup) = (server(false), server(true));
    let (engine, _) = make_engine("quiet_snapshots_files", vec![primary.clone(), backup]);
    let id = add(&engine, &[("big.bin", 3), ("small.bin", 1)], "a.nzb");
    let small = job(&engine, id).files.iter().find(|f| f.name == "small.bin").unwrap().id;
    let tickets: Vec<ArticleTicket> = std::iter::from_fn(|| claim(&engine, primary.id)).collect();
    let ticket = tickets.iter().find(|t| t.file_id == small).unwrap();
    let before = engine.snapshot();
    // A damaged copy goes back for the backup: no progress, but the file list shows the yEnc name.
    complete(&engine, ticket, decoded("renamed.bin", false), 0);
    let after = engine.snapshot();
    assert_eq!(job(&engine, id).file(small).unwrap().name, "renamed.bin");
    assert_eq!(after.jobs, before.jobs, "the job summaries alone do not show it");
    assert_ne!(after.version, before.version);
}

// MARK: - Remote API

/// A blocking HTTP/1.1 request against 127.0.0.1; returns the parsed JSON body.
fn http(port: u16, method: &str, path: &str, headers: &[(&str, String)], body: &[u8]) -> Option<serde_json::Value> {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        request += &format!("{k}: {v}\r\n");
    }
    request += "\r\n";
    stream.write_all(request.as_bytes()).ok()?;
    stream.write_all(body).ok()?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).ok()?;
    let split = memchr::memmem::find(&response, b"\r\n\r\n")?;
    serde_json::from_slice(&response[split + 4..]).ok()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

#[test]
fn api_drops_clients_that_never_send_a_request() {
    let (engine, _) = make_engine("api_drop", vec![]);
    let port = free_port();
    let server = crate::api::ApiServer::start_with_timeout(
        Arc::downgrade(engine.core()),
        &engine.handle,
        port as i64,
        "k",
        "",
        Duration::from_millis(300),
    )
    .unwrap();
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut buf = [0u8; 10];
    // The server closes the idle connection: read returns 0 (EOF) well before our 3 s timeout.
    assert_eq!(stream.read(&mut buf).unwrap(), 0);
    server.stop();
}

#[test]
fn api_add_refuses_local_file_urls() {
    let (engine, root) = make_engine("api_local_url", vec![]);
    engine.update_settings(|s| s.delete_nzb_after_add = true);
    let local = root.join("keep.nzb");
    std::fs::write(&local, r#"<nzb><file subject="&quot;a.bin&quot;"><segments><segment bytes="1" number="1">x@y</segment></segments></file></nzb>"#)
        .unwrap();
    let api = crate::api::Api::new(Arc::downgrade(engine.core()), "k", "");
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let call = |path: &str, query: &[(&str, &str)]| -> serde_json::Value {
        let request = crate::api::HttpRequest {
            method: "GET".into(),
            path: path.into(),
            query: query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            ..Default::default()
        };
        let data = rt.block_on(api.respond(&request, "127.0.0.1"));
        let split = memchr::memmem::find(&data, b"\r\n\r\n").unwrap();
        serde_json::from_slice(&data[split + 4..]).unwrap()
    };
    let nonce = call("/api/auth/nonce", &[])["authNonce"].as_str().unwrap().to_string();
    let hash = crate::api::login_hash(&nonce, "c", "k");
    let session = call("/api/auth/login", &[("nonce", &nonce), ("cnonce", "c"), ("hash", &hash)])["sessionID"].as_str().unwrap().to_string();
    let url = crate::settings::file_url::to_url(&local);
    let result = call("/api/nzb/add", &[("sessionid", &session), ("url", url.trim_end_matches('/'))]);
    assert_eq!(result["result"], "error");
    assert!(engine.snapshot().jobs.is_empty());
    assert!(local.exists());
}

// MARK: - End to end (needs par2 and 7-Zip)

struct Tools {
    par2: PathBuf,
    seven_zip: PathBuf,
}

fn tools() -> Option<Tools> {
    let par2 = find_tool(&["par2"]);
    let seven_zip = find_tool(&["7zz", "7z"]);
    match (par2, seven_zip) {
        (Some(par2), Some(seven_zip)) => Some(Tools { par2, seven_zip }),
        _ => {
            eprintln!("skipped: needs par2 and 7-Zip");
            None
        }
    }
}

struct Release {
    source: Vec<u8>,
    files: Vec<PathBuf>,
    root: PathBuf,
}

/// A 7z split archive with PAR2 recovery data, like a typical post.
fn make_release(name: &str, tools: &Tools, payload_size: usize, password: Option<&str>) -> Release {
    let root = temp_dir(name);
    let staging = root.join("staging");
    let post = root.join("post");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::create_dir_all(&post).unwrap();
    let source = random_data(payload_size, payload_size as u64);
    std::fs::write(staging.join("Great.Movie.2026.mkv"), &source).unwrap();
    std::fs::write(staging.join("release.nfo"), "release notes").unwrap();
    let archive = post.join("a9f3c7e1b2d4.7z").to_string_lossy().into_owned();
    let mut args: Vec<String> = vec!["a".into(), "-v1m".into(), "-mx=0".into(), archive, "Great.Movie.2026.mkv".into(), "release.nfo".into()];
    if let Some(password) = password {
        args.insert(1, format!("-p{password}"));
        args.insert(1, "-mhe=on".into());
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    shell(&tools.seven_zip, &args, &staging).unwrap();
    let mut volumes: Vec<String> = std::fs::read_dir(&post).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    volumes.sort();
    let block = format!("-s{}", if payload_size >= 1_000_000 { 65536 } else { 8192 });
    let mut par2_args = vec!["c", "-q", "-r15", "-n3", block.as_str(), "a9f3c7e1b2d4.par2"];
    par2_args.extend(volumes.iter().map(String::as_str));
    shell(&tools.par2, &par2_args, &post).unwrap();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&post).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    Release { source, files, root }
}

fn start_engine(root: &Path, servers: &[(&FakeNntpServer, bool)]) -> Engine {
    let engine = Engine::with_memory_credentials(root.join("support"));
    engine.set_settings(EngineSettings {
        download_folder: root.join("incomplete"),
        completed_folder: root.join("complete"),
        prevent_sleep_while_downloading: false,
        socket_timeout: 5.0,
        servers: servers
            .iter()
            .map(|(server, backup)| ServerConfig {
                host: "127.0.0.1".into(),
                port: server.port() as i64,
                use_tls: false,
                connections: 4,
                is_backup: *backup,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    });
    engine.start();
    engine
}

fn wait_until_finished(engine: &Engine, id: Uuid) -> JobSummary {
    let finished = wait_for(Duration::from_secs(90), || {
        let state = engine.job(id).map(|j| j.state);
        state.is_some_and(|s| s.is_finished() || s == JobState::PasswordProtected)
    });
    let job = engine.job(id).unwrap();
    assert!(finished, "timed out in state {:?} ({})", job.state, job.status_text);
    job
}

#[test]
fn e2e_downloads_extracts_and_skips_recovery_volumes() {
    let Some(tools) = tools() else { return };
    let release = make_release("e2e_smart", &tools, 3_000_000, None);
    let post = TestRelease::new(&release.files).unwrap();
    let server = FakeNntpServer::new(post.articles.clone());
    let engine = start_engine(&release.root, &[(&server, false)]);

    let id = engine.add_nzb_data(&post.nzb, "Great.Movie.2026.nzb", AddOptions::default()).unwrap();
    let job = wait_until_finished(&engine, id);
    assert_eq!(job.state, JobState::Done, "{}", job.status_text);
    assert!(job.used_smart_par2_skip);
    let output = job.completed_path.unwrap();
    assert_eq!(crate::util::file_name(&output), "Great Movie 2026");
    assert_eq!(std::fs::read(output.join("Great.Movie.2026.mkv")).unwrap(), release.source);
    // Cleanup removed the archive, par2 and nfo files.
    let names: Vec<String> = crate::util::entries_in(&output).iter().map(|p| crate::util::file_name(p)).collect();
    assert_eq!(names, ["Great.Movie.2026.mkv"]);
    // Smart downloading never asked for recovery volumes.
    let volume_ids: std::collections::HashSet<&String> =
        post.message_ids.iter().filter(|(name, _)| name.contains(".vol")).flat_map(|(_, ids)| ids).collect();
    assert!(server.body_requests().iter().all(|id| !volume_ids.contains(id)));
    engine.stop();
}

#[test]
fn e2e_fetches_recovery_volumes_and_repairs_missing_articles() {
    let Some(tools) = tools() else { return };
    let release = make_release("e2e_repair", &tools, 3_000_000, None);
    let post = TestRelease::new(&release.files).unwrap();
    let mut articles = post.articles.clone();
    // Drop three articles from the first archive volume.
    for id in post.message_ids["a9f3c7e1b2d4.7z.001"].iter().take(3) {
        articles.remove(id);
    }
    let server = FakeNntpServer::new(articles);
    let engine = start_engine(&release.root, &[(&server, false)]);

    let id = engine.add_nzb_data(&post.nzb, "Great.Movie.2026.nzb", AddOptions::default()).unwrap();
    let job = wait_until_finished(&engine, id);
    assert_eq!(job.state, JobState::Done, "{}", job.status_text);
    assert_eq!(job.failed_article_count, 3);
    assert!(!job.used_smart_par2_skip);
    // Recovery volumes were fetched for the repair. (A done job's files are listed from its folder,
    // which no longer holds them, so ask the server what it served.)
    let volume_ids: std::collections::HashSet<&String> =
        post.message_ids.iter().filter(|(name, _)| name.contains(".vol")).flat_map(|(_, ids)| ids).collect();
    assert!(server.body_requests().iter().any(|id| volume_ids.contains(id)));
    assert_eq!(std::fs::read(job.completed_path.unwrap().join("Great.Movie.2026.mkv")).unwrap(), release.source);
    engine.stop();
}

#[test]
fn e2e_backup_server_fills_in_missing_articles() {
    let Some(tools) = tools() else { return };
    let release = make_release("e2e_backup", &tools, 1_500_000, None);
    let post = TestRelease::new(&release.files).unwrap();
    let mut partial = post.articles.clone();
    let missing: Vec<String> = post.message_ids["a9f3c7e1b2d4.7z.001"].iter().take(5).cloned().collect();
    for id in &missing {
        partial.remove(id);
    }
    let primary = FakeNntpServer::new(partial);
    let backup = FakeNntpServer::new(post.articles.clone());
    let engine = start_engine(&release.root, &[(&primary, false), (&backup, true)]);

    let id = engine.add_nzb_data(&post.nzb, "Great.Movie.2026.nzb", AddOptions::default()).unwrap();
    let job = wait_until_finished(&engine, id);
    assert_eq!(job.state, JobState::Done, "{}", job.status_text);
    assert_eq!(job.failed_article_count, 0);
    // The backup was only asked for what the primary lacked.
    let asked: std::collections::HashSet<String> = backup.body_requests().into_iter().collect();
    assert_eq!(asked, missing.into_iter().collect());
    assert_eq!(std::fs::read(job.completed_path.unwrap().join("Great.Movie.2026.mkv")).unwrap(), release.source);
    engine.stop();
}

#[test]
fn e2e_extracts_with_password_and_asks_when_missing() {
    let Some(tools) = tools() else { return };
    let release = make_release("e2e_password", &tools, 500_000, Some("hunter2"));
    let post = TestRelease::new(&release.files).unwrap();
    let server = FakeNntpServer::new(post.articles.clone());
    let engine = start_engine(&release.root, &[(&server, false)]);

    let id = engine.add_nzb_data(&post.nzb, "Great.Movie.2026.nzb", AddOptions::default()).unwrap();
    assert_eq!(wait_until_finished(&engine, id).state, JobState::PasswordProtected);
    engine.set_job_password(id, "hunter2");
    let job = wait_until_finished(&engine, id);
    assert_eq!(job.state, JobState::Done, "{}", job.status_text);
    assert_eq!(std::fs::read(job.completed_path.unwrap().join("Great.Movie.2026.mkv")).unwrap(), release.source);
    engine.stop();
}

#[test]
fn e2e_remote_api_login_add_and_list() {
    let Some(tools) = tools() else { return };
    let release = make_release("e2e_api", &tools, 200_000, None);
    let post = TestRelease::new(&release.files).unwrap();
    let server = FakeNntpServer::new(post.articles.clone());
    let engine = start_engine(&release.root, &[(&server, false)]);
    let port = free_port();
    engine.update_settings(|s| {
        s.remote_port = port as i64;
        s.remote_api_key = "testkey".into();
        s.remote_control_enabled = true;
    });
    let get = |path: &str| http(port, "GET", path, &[], b"");
    // Settings are applied after a short debounce; wait for the server to come up.
    assert!(wait_for(WAIT, || get("/api/app/apilevel").is_some()));
    assert_eq!(get("/api/nzb").unwrap()["result"], "not logged in");
    let nonce = get("/api/auth/nonce").unwrap()["authNonce"].as_str().unwrap().to_string();
    let hash: String = percent_encoding::utf8_percent_encode(&crate::api::login_hash(&nonce, "abc", "testkey"), percent_encoding::NON_ALPHANUMERIC).to_string();
    let login = get(&format!("/api/auth/login?nonce={nonce}&cnonce=abc&hash={hash}")).unwrap();
    assert_eq!(login["loginResult"], "successful");
    let session = login["sessionID"].as_str().unwrap().to_string();
    assert_eq!(get(&format!("/api/app/apilevel?sessionid={session}")).unwrap()["apilevel"], "2.3");

    // Multipart upload, the way Sonarr sends NZBs.
    let mut body = b"--XYZ\r\nContent-Disposition: form-data; name=\"name\"; filename=\"Api.Upload.nzb\"\r\nContent-Type: application/x-nzb\r\n\r\n".to_vec();
    body.extend_from_slice(&post.nzb);
    body.extend_from_slice(b"\r\n--XYZ--\r\n");
    let added = http(
        port,
        "POST",
        &format!("/api/nzb/add?sessionid={session}&priority=1&groupname=TV"),
        &[("Content-Type", "multipart/form-data; boundary=XYZ".into())],
        &body,
    )
    .unwrap();
    assert_eq!(added["result"], "ok");
    let id = added["id"].as_i64().unwrap();

    let list = get(&format!("/api/nzb?sessionid={session}")).unwrap();
    assert!(list["nzbs"].as_array().unwrap().iter().any(|n| n["id"] == id && n["uiTitle"] == "Api Upload" && n["groupName"] == "TV"));
    // Sonarr and Radarr list only their own group.
    let tv = get(&format!("/api/nzb?sessionid={session}&groupName=tv")).unwrap();
    assert_eq!(tv["nzbs"].as_array().unwrap().len(), 1);
    let movies = get(&format!("/api/nzb?sessionid={session}&groupName=Movies")).unwrap();
    assert!(movies["nzbs"].as_array().unwrap().is_empty());
    let groups = get(&format!("/api/group?sessionid={session}")).unwrap();
    assert!(groups["groups"].as_array().unwrap().iter().any(|g| g["groupName"] == "TV"));
    assert_eq!(get(&format!("/api/nzb/{id}/pause?sessionid={session}")).unwrap()["result"], "ok");
    assert!(engine.snapshot().jobs.iter().find(|j| j.api_id == id).unwrap().is_paused);
    engine.stop();
}

#[test]
fn downloads_from_servers_that_want_a_group_selected() {
    // Pipelined requests get 412 there; the connection falls back to one request at a time with GROUP.
    let root = temp_dir("group_first");
    let source = random_data(300_000, 7);
    std::fs::create_dir_all(root.join("post")).unwrap();
    std::fs::write(root.join("post/data.bin"), &source).unwrap();
    let post = TestRelease::new(&[root.join("post/data.bin")]).unwrap();
    let server = FakeNntpServer::requiring_group(post.articles.clone());
    let engine = start_engine(&root, &[(&server, false)]);
    let id = engine.add_nzb_data(&post.nzb, "Group.First.nzb", AddOptions::default()).unwrap();
    let job = wait_until_finished(&engine, id);
    assert_eq!(job.state, JobState::Done, "{}", job.status_text);
    assert_eq!(std::fs::read(job.completed_path.unwrap().join("data.bin")).unwrap(), source);
    engine.stop();
}

#[test]
fn e2e_queue_survives_restart() {
    let Some(tools) = tools() else { return };
    let release = make_release("e2e_restart", &tools, 200_000, None);
    let post = TestRelease::new(&release.files).unwrap();
    let server = FakeNntpServer::new(post.articles.clone());
    let first = start_engine(&release.root, &[(&server, false)]);
    let id = first
        .add_nzb_data(&post.nzb, "Persisted.nzb", AddOptions { priority: JobPriority::High, paused: Some(true), ..Default::default() })
        .unwrap();
    let original = job(&first, id);
    first.stop();
    drop(first);

    let second = Engine::with_memory_credentials(release.root.join("support"));
    second.start();
    let restored = second.inspect(|jobs| jobs[0].clone());
    assert_eq!(restored.id, id);
    assert_eq!(restored.title, "Persisted");
    assert!(restored.is_paused);
    assert_eq!(restored.priority, JobPriority::High);
    assert_eq!(restored.total_article_count(), original.total_article_count());
    let skipped = |j: &Job| j.files.iter().filter(|f| f.is_skipped).count();
    assert_eq!(skipped(&restored), skipped(&original));
    second.stop();
}

#[test]
fn the_watch_folder_forgets_files_that_are_gone() {
    let (engine, root) = make_engine("watch_folder_forgets", vec![]);
    let watch = root.join("watch");
    std::fs::create_dir_all(&watch).unwrap();
    engine.update_settings(|s| {
        s.watch_folder = Some(watch.clone());
        s.watch_folder_enabled = true;
    });
    std::fs::write(watch.join("a.nzb"), nzb(&[("a.bin", 1)])).unwrap();
    engine.mutate(|st| st.scan_watch_folder());
    assert_eq!(engine.inspect(|jobs| jobs.len()), 1);
    assert_eq!(engine.mutate(|st| st.watched_files.len()), 1);
    // Seen files are not added twice.
    engine.mutate(|st| st.scan_watch_folder());
    assert_eq!(engine.inspect(|jobs| jobs.len()), 1);
    std::fs::remove_file(watch.join("a.nzb")).unwrap();
    engine.mutate(|st| st.scan_watch_folder());
    assert_eq!(engine.mutate(|st| st.watched_files.len()), 0);
}

#[test]
fn an_unreadable_watch_folder_is_reported_once() {
    let (engine, root) = make_engine("watch_folder_unreadable", vec![]);
    let watch = root.join("missing");
    engine.update_settings(|s| {
        s.watch_folder = Some(watch.clone());
        s.watch_folder_enabled = true;
    });
    engine.mutate(|st| st.scan_watch_folder());
    let error = engine.snapshot().last_error.clone().expect("an error about the watch folder");
    assert!(error.contains("watch folder"), "{error}");
    // Not again on every scan…
    engine.clear_error();
    engine.mutate(|st| st.scan_watch_folder());
    assert_eq!(engine.snapshot().last_error, None);
    // …but again once it worked in between.
    std::fs::create_dir_all(&watch).unwrap();
    engine.mutate(|st| st.scan_watch_folder());
    std::fs::remove_dir_all(&watch).unwrap();
    engine.mutate(|st| st.scan_watch_folder());
    assert!(engine.snapshot().last_error.is_some());
}

#[test]
fn progress_of_a_stored_job_survives_restarts() {
    let primary = server(false);
    let (engine, root) = make_engine("stored_progress", vec![primary.clone()]);
    engine.start();
    let id = add(&engine, &[("a.bin", 3)], "a.nzb");
    engine.stop();
    // The second session updates the stored rows instead of writing the job again.
    engine.start();
    let ticket = claim(&engine, primary.id).expect("an article to download");
    complete(&engine, &ticket, decoded("a.bin", true), 1000);
    engine.stop();
    drop(engine);

    let restored = Engine::with_memory_credentials(root.join("support"));
    restored.start();
    let file = &job(&restored, id).files[0];
    assert_eq!(file.articles[ticket.index].state, ArticleState::Done);
    assert!(file.articles[ticket.index].crc_valid);
    assert_eq!(file.articles.iter().filter(|a| a.state == ArticleState::Done).count(), 1);
    assert_eq!(file.downloaded_bytes, 1000);
    restored.stop();
}
