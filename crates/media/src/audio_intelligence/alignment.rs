use std::{cmp::Ordering, collections::HashSet};

use vibe_cs_domain::{BeatAlignedClip, BeatAlignmentDraft, BeatAlignmentRequest};

use crate::{MediaError, MediaResult};

use super::{MAXIMUM_ALIGNMENT_BEATS, MAXIMUM_ALIGNMENT_CLIPS, MAXIMUM_TIMELINE_SECONDS};

/// Produces a deterministic advisory timing draft. This function never writes
/// to an editor project or mutates source media.
///
/// # Errors
///
/// Returns an error for malformed beat grids, invalid clip constraints, or
/// request collections above their documented bounds.
pub fn plan_clip_alignment(request: &BeatAlignmentRequest) -> MediaResult<BeatAlignmentDraft> {
    validate_alignment_request(request)?;
    let beats = &request.beats;
    let options = request.options;
    let mut clips = Vec::with_capacity(request.clips.len());
    let mut unplaced = Vec::new();
    let mut cursor = options.timeline_start_seconds;

    for clip in &request.clips {
        let Some(start_position) = beats
            .iter()
            .position(|beat| beat.time_seconds + f64::EPSILON >= cursor)
        else {
            unplaced.push(clip.clip_id.clone());
            continue;
        };
        let source_duration = clip.source_duration_seconds;
        let default_minimum = source_duration * (1.0 - options.maximum_duration_change_ratio);
        let default_maximum = source_duration * (1.0 + options.maximum_duration_change_ratio);
        let minimum = clip.minimum_duration_seconds.unwrap_or(default_minimum);
        let maximum = clip.maximum_duration_seconds.unwrap_or(default_maximum);
        if !minimum.is_finite() || !maximum.is_finite() || minimum <= 0.0 || maximum < minimum {
            return Err(MediaError::InvalidInput(format!(
                "clip {} has invalid duration constraints",
                clip.clip_id
            )));
        }

        let start = beats[start_position].time_seconds;
        let preferred_span = clip.preferred_beats.map(usize::from);
        let target_duration = preferred_span
            .and_then(|span| beats.get(start_position.saturating_add(span)))
            .map_or(source_duration, |beat| beat.time_seconds - start);
        let candidate = beats
            .iter()
            .enumerate()
            .skip(start_position + 1)
            .take_while(|(_, beat)| beat.time_seconds - start <= maximum + f64::EPSILON)
            .filter(|(_, beat)| beat.time_seconds - start >= minimum - f64::EPSILON)
            .map(|(position, beat)| {
                let duration = beat.time_seconds - start;
                let duration_score = (duration - target_duration).abs() / source_duration;
                let preferred_score = preferred_span.map_or(0.0, |span| {
                    let actual = position - start_position;
                    actual.abs_diff(span) as f64 / f64::from(span.max(1) as u32)
                });
                let strength_bonus = if options.prefer_strong_boundaries {
                    f64::from(beat.strength) * 0.15
                } else {
                    0.0
                };
                let phrase_bonus = if (position - start_position)
                    .is_multiple_of(usize::from(options.beats_per_phrase))
                {
                    0.1
                } else {
                    0.0
                };
                (
                    position,
                    duration_score + preferred_score * 0.75 - strength_bonus - phrase_bonus,
                )
            })
            .min_by(|left, right| {
                left.1
                    .partial_cmp(&right.1)
                    .unwrap_or(Ordering::Equal)
                    .then_with(|| left.0.cmp(&right.0))
            });

        let Some((end_position, _)) = candidate else {
            unplaced.push(clip.clip_id.clone());
            continue;
        };
        let end = beats[end_position].time_seconds;
        let duration = end - start;
        let mut rationale = vec![format!(
            "Snapped to beat {} through beat {}.",
            beats[start_position].index, beats[end_position].index
        )];
        if let Some(preferred_beats) = clip.preferred_beats {
            rationale.push(format!(
                "Preferred a {preferred_beats}-beat span while respecting duration bounds."
            ));
        } else {
            rationale.push("Minimized the change from source duration.".to_owned());
        }
        if options.prefer_strong_boundaries {
            rationale
                .push("Favored stronger musical boundaries when scores were close.".to_owned());
        }
        clips.push(BeatAlignedClip {
            clip_id: clip.clip_id.clone(),
            timeline_start_seconds: start,
            timeline_end_seconds: end,
            planned_duration_seconds: duration,
            source_duration_seconds: source_duration,
            duration_change_ratio: (duration - source_duration) / source_duration,
            start_beat_index: beats[start_position].index,
            end_beat_index: beats[end_position].index,
            rationale,
        });
        cursor = end;
    }

    Ok(BeatAlignmentDraft {
        advisory_only: true,
        clips,
        unplaced_clip_ids: unplaced,
        constraints: vec![
            "The draft does not modify the editor project or source files.".to_owned(),
            format!(
                "Each duration stays within explicit clip bounds or ±{:.0}% of its source duration.",
                options.maximum_duration_change_ratio * 100.0
            ),
            "Clip order is preserved and cuts are selected from the supplied beat grid.".to_owned(),
        ],
    })
}

fn validate_alignment_request(request: &BeatAlignmentRequest) -> MediaResult<()> {
    let options = request.options;
    if request.beats.len() < 2
        || request.beats.len() > MAXIMUM_ALIGNMENT_BEATS
        || request.clips.is_empty()
        || request.clips.len() > MAXIMUM_ALIGNMENT_CLIPS
        || !options.timeline_start_seconds.is_finite()
        || !(0.0..=MAXIMUM_TIMELINE_SECONDS).contains(&options.timeline_start_seconds)
        || !options.maximum_duration_change_ratio.is_finite()
        || !(0.0..=0.9).contains(&options.maximum_duration_change_ratio)
        || !(1..=16).contains(&options.beats_per_phrase)
    {
        return Err(MediaError::InvalidInput(
            "invalid or unbounded beat alignment request".to_owned(),
        ));
    }
    let valid_beats = request.beats.iter().enumerate().all(|(position, beat)| {
        beat.time_seconds.is_finite()
            && beat.time_seconds >= 0.0
            && beat.time_seconds <= MAXIMUM_TIMELINE_SECONDS
            && beat.strength.is_finite()
            && (0.0..=1.0).contains(&beat.strength)
            && position
                .checked_sub(1)
                .is_none_or(|previous| request.beats[previous].time_seconds < beat.time_seconds)
    });
    let mut clip_ids = HashSet::with_capacity(request.clips.len());
    let valid_clips = request.clips.iter().all(|clip| {
        let valid_optional_duration = |duration: Option<f64>| {
            duration.is_none_or(|value| {
                value.is_finite() && (f64::EPSILON..=MAXIMUM_TIMELINE_SECONDS).contains(&value)
            })
        };
        !clip.clip_id.trim().is_empty()
            && clip.clip_id.len() <= 256
            && clip_ids.insert(clip.clip_id.as_str())
            && clip.source_duration_seconds.is_finite()
            && (f64::EPSILON..=MAXIMUM_TIMELINE_SECONDS).contains(&clip.source_duration_seconds)
            && valid_optional_duration(clip.minimum_duration_seconds)
            && valid_optional_duration(clip.maximum_duration_seconds)
            && clip
                .minimum_duration_seconds
                .zip(clip.maximum_duration_seconds)
                .is_none_or(|(minimum, maximum)| minimum <= maximum)
            && clip
                .preferred_beats
                .is_none_or(|beats| beats > 0 && beats <= 256)
    });
    if !valid_beats || !valid_clips {
        return Err(MediaError::InvalidInput(
            "beat grid or clip inputs are malformed".to_owned(),
        ));
    }
    Ok(())
}
