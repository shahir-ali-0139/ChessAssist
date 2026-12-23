//! Model class mappings and detection-to-board conversion.
use crate::{board::BoardGeometry, fen::flip_board, Color};

pub const CHESSBOARD_CLASS_ID: u8 = 12;
pub const CLASS_TO_FEN: [char; 12] = ['p', 'r', 'n', 'b', 'q', 'k', 'P', 'R', 'N', 'B', 'Q', 'K'];
pub const PROMOTION_PIECE_IDS: [u8; 4] = [10, 7, 9, 8];
pub const PROMOTION_PIECE_IDS_BLACK: [u8; 4] = [4, 1, 3, 2];

#[derive(Debug, Clone, Copy)]
pub struct Detection {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub confidence: f64,
    pub class_id: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DetectedBoard {
    pub geometry: BoardGeometry,
    pub fen: String,
}

pub fn get_fen_from_position(
    color: Color,
    boxes: &[Detection],
) -> Result<Option<DetectedBoard>, String> {
    let Some(board) = boxes.iter().find(|b| b.class_id == CHESSBOARD_CLASS_ID) else {
        return Ok(None);
    };
    let geometry = BoardGeometry::new(board.x, board.y, board.width / 8.0)?;
    let mut grid = [[' '; 8]; 8];
    let mut confidence = [[0.0; 8]; 8];
    for b in boxes.iter().filter(|b| b.class_id != CHESSBOARD_CLASS_ID) {
        if [b.x, b.y, b.width, b.height, b.confidence]
            .iter()
            .any(|v| !v.is_finite())
            || b.width < 0.0
            || b.height < 0.0
        {
            return Err("Invalid detection coordinates".into());
        }
        let col = ((b.x + b.width / 2.0 - board.x) / geometry.square_size).floor();
        let row = ((b.y + b.height / 2.0 - board.y) / geometry.square_size).floor();
        if !(0.0..8.0).contains(&col) || !(0.0..8.0).contains(&row) {
            continue;
        }
        let (col, row) = (col as usize, row as usize);
        if b.confidence > confidence[row][col] {
            grid[row][col] = *CLASS_TO_FEN
                .get(b.class_id as usize)
                .ok_or("Unknown piece class")?;
            confidence[row][col] = b.confidence;
        }
    }
    if grid.iter().flatten().filter(|&&p| p == 'K').count() != 1
        || grid.iter().flatten().filter(|&&p| p == 'k').count() != 1
    {
        return Ok(None);
    }
    let mut rows = Vec::new();
    for row in grid {
        let mut text = String::new();
        let mut empty = 0u8;
        for cell in row {
            if cell == ' ' {
                empty += 1;
            } else {
                if empty > 0 {
                    text.push(char::from(b'0' + empty));
                    empty = 0;
                }
                text.push(cell);
            }
        }
        if empty > 0 {
            text.push(char::from(b'0' + empty));
        }
        rows.push(text);
    }
    // The caller supplies active color; pixels alone do not establish move history.
    let mut fen = format!("{} {} - - 0 1", rows.join("/"), color.fen());
    if color == Color::Black {
        fen = flip_board(&fen)?;
    }
    Ok(Some(DetectedBoard { geometry, fen }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardOrientation {
    /// White pieces occupy the bottom ranks (standard view as White).
    WhiteBottom,
    /// Black pieces occupy the bottom ranks (flipped view as Black).
    BlackBottom,
    /// Armies are separated horizontally rather than vertically (90°/270° rotated board).
    Rotated,
    /// Too few pieces or mixed endgame; orientation cannot be determined reliably.
    Unknown,
}

/// Checks board and average piece detection confidence before trusting a frame.
pub fn board_confidence(boxes: &[Detection]) -> Option<(f64, f64)> {
    let board = boxes.iter().find(|b| b.class_id == CHESSBOARD_CLASS_ID)?;
    if !board.confidence.is_finite() {
        return None;
    }
    let (sum, count) = boxes
        .iter()
        .filter(|b| b.class_id != CHESSBOARD_CLASS_ID && b.confidence.is_finite())
        .fold((0.0_f64, 0u32), |(acc, n), b| (acc + b.confidence, n + 1));
    let avg_piece = if count > 0 {
        sum / f64::from(count)
    } else {
        0.0
    };
    Some((board.confidence, avg_piece))
}

/// Detects board orientation (White at bottom, Black at bottom, sideways/rotated, or unknown).
pub fn detect_board_orientation(boxes: &[Detection]) -> Result<BoardOrientation, String> {
    let Some(board) = get_fen_from_position(Color::White, boxes)? else {
        return Ok(BoardOrientation::Unknown);
    };
    let placement = board.fen.split(' ').next().unwrap_or_default();
    let (mut white_row, mut black_row) = ((0.0, 0u32), (0.0, 0u32));
    let (mut white_col, mut black_col) = ((0.0, 0u32), (0.0, 0u32));
    for (row, rank) in placement.split('/').enumerate() {
        let mut col = 0usize;
        for ch in rank.chars() {
            if let Some(skip) = ch.to_digit(10) {
                col += skip as usize;
                continue;
            }
            if ch.is_ascii_alphabetic() {
                if ch.is_ascii_uppercase() {
                    white_row.0 += row as f64;
                    white_row.1 += 1;
                    white_col.0 += col as f64;
                    white_col.1 += 1;
                } else {
                    black_row.0 += row as f64;
                    black_row.1 += 1;
                    black_col.0 += col as f64;
                    black_col.1 += 1;
                }
            }
            col += 1;
        }
    }
    if white_row.1 < MIN_PIECES_FOR_COLOR || black_row.1 < MIN_PIECES_FOR_COLOR {
        return Ok(BoardOrientation::Unknown);
    }
    let row_gap = white_row.0 / f64::from(white_row.1) - black_row.0 / f64::from(black_row.1);
    let col_gap = white_col.0 / f64::from(white_col.1) - black_col.0 / f64::from(black_col.1);
    if row_gap.abs() >= MIN_ROW_GAP && row_gap.abs() >= col_gap.abs() {
        Ok(if row_gap > 0.0 {
            BoardOrientation::WhiteBottom
        } else {
            BoardOrientation::BlackBottom
        })
    } else if col_gap.abs() >= MIN_ROW_GAP && col_gap.abs() > row_gap.abs() {
        Ok(BoardOrientation::Rotated)
    } else {
        Ok(BoardOrientation::Unknown)
    }
}

/// Standard chess starting piece placement (rank 8 to rank 1).
pub const STARTING_PLACEMENT: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR";

/// Returns true when the FEN placement represents a fresh starting position.
pub fn is_starting_position(fen: &str) -> bool {
    let placement = fen.split_whitespace().next().unwrap_or("");
    if placement == STARTING_PLACEMENT {
        return true;
    }
    // Also tolerate minor single-piece occlusion in starting setup: at least 30 pieces
    // strictly on the four home ranks (rows 0, 1, 6, 7) with completely empty center ranks.
    let rows: Vec<&str> = placement.split('/').collect();
    if rows.len() != 8 {
        return false;
    }
    if !rows[2..6].iter().all(|&r| r == "8") {
        return false;
    }
    let home_pieces: usize = [rows[0], rows[1], rows[6], rows[7]]
        .iter()
        .flat_map(|r| r.chars())
        .filter(|c| c.is_ascii_alphabetic())
        .count();
    home_pieces >= 30
}

/// Whose pieces sit at the bottom of the screen. Chess sites and apps show the board
/// from the player's side, so this is the player's color. `None` when the board cannot
/// tell, such as a late endgame with the kings in the middle or a sideways rotated board.
pub fn bottom_color(boxes: &[Detection]) -> Result<Option<Color>, String> {
    Ok(match detect_board_orientation(boxes)? {
        BoardOrientation::WhiteBottom => Some(Color::White),
        BoardOrientation::BlackBottom => Some(Color::Black),
        BoardOrientation::Rotated | BoardOrientation::Unknown => None,
    })
}
const MIN_PIECES_FOR_COLOR: u32 = 3;
const MIN_ROW_GAP: f64 = 2.0;
pub const MIN_AVERAGE_PIECE_CONFIDENCE: f64 = 0.55;

#[cfg(test)]
mod tests {
    use super::*;
    fn boxes(rows: [&str; 8]) -> Vec<Detection> {
        let mut out = vec![Detection {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 800.0,
            confidence: 0.9,
            class_id: CHESSBOARD_CLASS_ID,
        }];
        for (row, text) in rows.iter().enumerate() {
            for (col, piece) in text.chars().enumerate() {
                if let Some(class) = CLASS_TO_FEN.iter().position(|&p| p == piece) {
                    out.push(Detection {
                        x: col as f64 * 100.0 + 10.0,
                        y: row as f64 * 100.0 + 10.0,
                        width: 80.0,
                        height: 80.0,
                        confidence: 0.9,
                        class_id: class as u8,
                    });
                }
            }
        }
        out
    }
    #[test]
    fn finds_the_side_at_the_bottom() {
        let white = boxes([
            "rnbqkbnr", "pppppppp", "........", "........", "........", "........", "PPPPPPPP",
            "RNBQKBNR",
        ]);
        assert_eq!(bottom_color(&white).unwrap(), Some(Color::White));
        let black = boxes([
            "RNBKQBNR", "PPPPPPPP", "........", "........", "........", "........", "pppppppp",
            "rnbkqbnr",
        ]);
        assert_eq!(bottom_color(&black).unwrap(), Some(Color::Black));
        // A middlegame seen from Black's side.
        let middlegame = boxes([
            "..KR...R", "PPP..PPP", "..N.B...", "...P....", "...pn...", "..n..p..", "pp...bpp",
            "r..q.rk.",
        ]);
        assert_eq!(bottom_color(&middlegame).unwrap(), Some(Color::Black));
    }
    #[test]
    fn asks_when_the_board_cannot_tell() {
        let endgame = boxes([
            "........", "........", "...k.p..", "..P.....", ".....K..", "........", "........",
            "........",
        ]);
        assert_eq!(bottom_color(&endgame).unwrap(), None);
        let mixed = boxes([
            "........", "..r..K..", ".p...P..", "...N.p..", "..P.n...", ".k...R..", "........",
            "........",
        ]);
        assert_eq!(bottom_color(&mixed).unwrap(), None);
        assert_eq!(bottom_color(&[]).unwrap(), None);
    }
    #[test]
    fn detects_rotated_boards_and_confidence() {
        let rotated_cw = boxes([
            "RP....pr", "NP....pn", "BP....pb", "QP....pq", "KP....pk", "BP....pb", "NP....pn",
            "RP....pr",
        ]);
        assert_eq!(
            detect_board_orientation(&rotated_cw).unwrap(),
            BoardOrientation::Rotated
        );
        assert_eq!(bottom_color(&rotated_cw).unwrap(), None);
        let rotated_ccw = boxes([
            "rp....PR", "np....PN", "bp....PB", "kp....PK", "qp....PQ", "bp....PB", "np....PN",
            "rp....PR",
        ]);
        assert_eq!(
            detect_board_orientation(&rotated_ccw).unwrap(),
            BoardOrientation::Rotated
        );
        let (board_conf, avg_piece_conf) = board_confidence(&rotated_cw).unwrap();
        assert!((board_conf - 0.9).abs() < 1e-6);
        assert!((avg_piece_conf - 0.9).abs() < 1e-6);
        assert!(board_confidence(&[]).is_none());
    }
    #[test]
    fn detects_starting_positions_for_new_games() {
        assert!(is_starting_position(
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
        ));
        assert!(is_starting_position(
            "rnbqkbnr/ppppppp1/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
        ));
        assert!(!is_starting_position(
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1"
        ));
        assert!(!is_starting_position(
            "4k3/8/8/8/8/8/8/4K3 w - - 0 1"
        ));
    }
    #[test]
    fn kings_orientation_confidence_and_missing_board() {
        let detection = |x, y, width, height, class_id| Detection {
            x,
            y,
            width,
            height,
            class_id,
            confidence: 0.95,
        };
        let mut boxes = vec![
            detection(0.0, 0.0, 800.0, 800.0, 12),
            detection(410.0, 10.0, 80.0, 80.0, 5),
            detection(410.0, 710.0, 80.0, 80.0, 11),
        ];
        assert_eq!(
            get_fen_from_position(Color::White, &boxes)
                .unwrap()
                .unwrap()
                .fen,
            "4k3/8/8/8/8/8/8/4K3 w - - 0 1"
        );
        assert_eq!(
            get_fen_from_position(Color::Black, &boxes)
                .unwrap()
                .unwrap()
                .fen,
            "3K4/8/8/8/8/8/8/3k4 b - - 0 1"
        );
        assert!(get_fen_from_position(Color::White, &[]).unwrap().is_none());
        boxes.push(Detection {
            confidence: 0.99,
            ..detection(410.0, 10.0, 80.0, 80.0, 4)
        });
        assert!(get_fen_from_position(Color::White, &boxes)
            .unwrap()
            .is_none());
    }
}
