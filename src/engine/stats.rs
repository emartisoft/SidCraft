use std::collections::HashMap;

use super::library::Library;

pub const MIN_PLAYS: u32 = 10;
pub const TOP_N: usize = 20;

#[derive(Clone, Debug)]
pub struct TrackRow {
    pub title: String,
    pub artist: String,
    pub source: String,
    pub plays: u32,
    pub stars: u8,
    pub score: f64,
}

#[derive(Clone, Debug)]
pub struct ArtistRow {
    pub name: String,
    pub plays: u64,
    pub tracks: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub tracked_tunes: usize,
    pub total_plays: u64,
    pub eligible_tunes: usize,
    pub average_rating: Option<f64>,
    pub top_tracks: Vec<TrackRow>,
    pub most_played: Vec<TrackRow>,
    pub top_artists: Vec<ArtistRow>,
}

#[derive(Default)]
struct ArtistTotals {
    plays: u64,
    tracks: usize,
}

pub fn compute(library: &Library) -> Stats {
    let mut stats = Stats {
        tracked_tunes: library.ratings.len(),
        ..Stats::default()
    };
    let mut artists: HashMap<String, ArtistTotals> = HashMap::new();
    let mut candidates = Vec::new();

    for entry in library.ratings.values() {
        stats.total_plays += u64::from(entry.plays);

        if entry.plays > 0 {
            let artist = entry.artist.trim();
            if !artist.is_empty() {
                let totals = artists.entry(artist.to_owned()).or_default();
                totals.plays += u64::from(entry.plays);
                totals.tracks += 1;
            }
        }

        let stars = entry.stars();
        if entry.plays < MIN_PLAYS || stars == 0 {
            continue;
        }

        candidates.push(TrackRow {
            title: track_title(&entry.title, &entry.path),
            artist: short_artist(&entry.artist),
            source: entry.path.clone(),
            plays: entry.plays,
            stars,
            score: 0.0,
        });
    }

    stats.eligible_tunes = candidates.len();
    if !candidates.is_empty() {
        let average = candidates
            .iter()
            .map(|row| f64::from(row.stars))
            .sum::<f64>()
            / candidates.len() as f64;
        stats.average_rating = Some(average);

        let mut play_counts: Vec<u32> = candidates.iter().map(|row| row.plays).collect();
        let median_index = play_counts.len() / 2;
        play_counts.select_nth_unstable(median_index);
        let prior_weight = f64::from(play_counts[median_index].max(MIN_PLAYS));

        for row in &mut candidates {
            let plays = f64::from(row.plays);
            row.score = (plays / (plays + prior_weight)) * f64::from(row.stars)
                + (prior_weight / (plays + prior_weight)) * average;
        }

        candidates.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.plays.cmp(&a.plays))
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.artist.cmp(&b.artist))
        });
        stats.top_tracks = candidates.iter().take(TOP_N).cloned().collect();

        candidates.sort_by(|a, b| {
            b.plays
                .cmp(&a.plays)
                .then_with(|| b.stars.cmp(&a.stars))
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.artist.cmp(&b.artist))
        });
        stats.most_played = candidates.into_iter().take(TOP_N).collect();
    }

    let mut artist_rows: Vec<ArtistRow> = artists
        .into_iter()
        .map(|(name, totals)| ArtistRow {
            name: short_artist(&name),
            plays: totals.plays,
            tracks: totals.tracks,
        })
        .collect();
    artist_rows.sort_by(|a, b| b.plays.cmp(&a.plays).then_with(|| a.name.cmp(&b.name)));
    stats.top_artists = artist_rows.into_iter().take(TOP_N).collect();

    stats
}

fn track_title(title: &str, path: &str) -> String {
    if !title.trim().is_empty() {
        return title.trim().to_owned();
    }

    std::path::Path::new(path)
        .file_stem()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("Unknown SID tune")
        .to_owned()
}

fn short_artist(artist: &str) -> String {
    match (artist.rfind('('), artist.rfind(')')) {
        (Some(start), Some(end)) if start < end => artist[start + 1..end].trim().to_owned(),
        _ => artist.trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_tune(
        library: &mut Library,
        md5: &str,
        plays: u32,
        stars: u8,
        title: &str,
        artist: &str,
    ) {
        for _ in 0..plays {
            library.record_play(md5, &format!("/{title}.sid"), 1, title, artist);
        }
        library.set_rating(md5, stars);
    }

    #[test]
    fn track_rankings_require_ten_plays_and_a_rating() {
        let mut library = Library::default();
        add_tune(&mut library, "ten-plays", 10, 4, "Ten Plays", "Composer");
        add_tune(&mut library, "nine-plays", 9, 5, "Nine Plays", "Composer");
        add_tune(&mut library, "unrated", 12, 0, "Unrated", "Composer");

        let stats = compute(&library);

        assert_eq!(stats.eligible_tunes, 1);
        assert_eq!(stats.top_tracks.len(), 1);
        assert_eq!(stats.top_tracks[0].title, "Ten Plays");
        assert_eq!(stats.most_played.len(), 1);
        assert_eq!(stats.most_played[0].plays, 10);
    }

    #[test]
    fn artists_are_ranked_by_total_plays_across_played_tunes() {
        let mut library = Library::default();
        add_tune(&mut library, "first", 10, 5, "First", "Artist One");
        add_tune(&mut library, "second", 14, 0, "Second", "Artist One");
        add_tune(&mut library, "third", 12, 4, "Third", "Artist Two");

        let stats = compute(&library);

        assert_eq!(stats.top_artists[0].name, "Artist One");
        assert_eq!(stats.top_artists[0].plays, 24);
        assert_eq!(stats.top_artists[0].tracks, 2);
    }
}
