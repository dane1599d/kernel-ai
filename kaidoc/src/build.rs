//! The model's builder, shared by both readers: it keeps what is open
//! (paragraph, cell, row, table), counts against the [`Limits`], and merges
//! neighbouring text of the same marks into one run.

use crate::{Block, Cell, Doc, Error, Item, Limits, Para, Run, Table};
use alloc::string::String;
use alloc::vec::Vec;

/// Tables inside tables: the model's drop, clone and compare recurse once for
/// each, so this is not the caller's to raise.
const MAX_TABLE_DEPTH: usize = 32;

enum Frame {
    Body(Vec<Block>),
    Table(Vec<Vec<Cell>>),
    Row(Vec<Cell>),
    Cell(Vec<Block>),
}

pub(crate) struct Builder {
    limits: Limits,
    frames: Vec<Frame>,
    para: Option<Para>,
    paras: usize,
    cells: usize,
    text: usize,
}

impl Builder {
    pub(crate) fn new(limits: &Limits) -> Builder {
        Builder {
            limits: *limits,
            frames: alloc::vec![Frame::Body(Vec::new())],
            para: None,
            paras: 0,
            cells: 0,
            text: 0,
        }
    }

    pub(crate) fn in_para(&self) -> bool {
        self.para.is_some()
    }

    pub(crate) fn begin_para(&mut self) -> Result<(), Error> {
        if self.para.is_some() {
            return Err(Error::Malformed("a paragraph inside a paragraph"));
        }
        self.paras += 1;
        if self.paras > self.limits.max_paragraphs {
            return Err(Error::TooBig("paragraphs"));
        }
        self.para = Some(Para::default());
        Ok(())
    }

    /// Say what the open paragraph is (its properties may follow its start).
    pub(crate) fn mark(&mut self, heading: Option<u8>, item: Option<Item>) {
        if let Some(p) = self.para.as_mut() {
            p.heading = heading;
            p.item = item;
        }
    }

    /// Text in the open paragraph; outside one it is dropped.
    pub(crate) fn text(&mut self, text: &str, bold: bool, italic: bool) -> Result<(), Error> {
        let Some(para) = self.para.as_mut() else {
            return Ok(());
        };
        if text.is_empty() {
            return Ok(());
        }
        self.text += text.len();
        if self.text > self.limits.max_text {
            return Err(Error::TooBig("text"));
        }
        match para.runs.last_mut() {
            Some(run) if run.bold == bold && run.italic == italic => run.text.push_str(text),
            _ => para.runs.push(Run {
                text: String::from(text),
                bold,
                italic,
            }),
        }
        Ok(())
    }

    pub(crate) fn end_para(&mut self) -> Result<(), Error> {
        let para = self
            .para
            .take()
            .ok_or(Error::Malformed("a stray paragraph end"))?;
        self.blocks()?.push(Block::Para(para));
        Ok(())
    }

    pub(crate) fn begin_table(&mut self) -> Result<(), Error> {
        self.blocks()?;
        self.count_cell()?;
        let depth = self
            .frames
            .iter()
            .filter(|f| matches!(f, Frame::Table(_)))
            .count();
        if depth >= MAX_TABLE_DEPTH {
            return Err(Error::TooBig("table depth"));
        }
        self.frames.push(Frame::Table(Vec::new()));
        Ok(())
    }

    pub(crate) fn begin_row(&mut self) -> Result<(), Error> {
        if !matches!(self.frames.last(), Some(Frame::Table(_))) {
            return Err(Error::Malformed("a row outside a table"));
        }
        self.count_cell()?;
        self.frames.push(Frame::Row(Vec::new()));
        Ok(())
    }

    pub(crate) fn begin_cell(&mut self) -> Result<(), Error> {
        if !matches!(self.frames.last(), Some(Frame::Row(_))) {
            return Err(Error::Malformed("a cell outside a row"));
        }
        self.count_cell()?;
        self.frames.push(Frame::Cell(Vec::new()));
        Ok(())
    }

    pub(crate) fn end_cell(&mut self) -> Result<(), Error> {
        let Some(Frame::Cell(blocks)) = self.frames.pop() else {
            return Err(Error::Malformed("a stray cell end"));
        };
        match self.frames.last_mut() {
            Some(Frame::Row(cells)) => cells.push(Cell { blocks }),
            _ => return Err(Error::Malformed("a stray cell end")),
        }
        Ok(())
    }

    pub(crate) fn end_row(&mut self) -> Result<(), Error> {
        let Some(Frame::Row(cells)) = self.frames.pop() else {
            return Err(Error::Malformed("a stray row end"));
        };
        match self.frames.last_mut() {
            Some(Frame::Table(rows)) => rows.push(cells),
            _ => return Err(Error::Malformed("a stray row end")),
        }
        Ok(())
    }

    pub(crate) fn end_table(&mut self) -> Result<(), Error> {
        let Some(Frame::Table(rows)) = self.frames.pop() else {
            return Err(Error::Malformed("a stray table end"));
        };
        self.blocks()?.push(Block::Table(Table { rows }));
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<Doc, Error> {
        match (self.frames.pop(), self.frames.is_empty(), &self.para) {
            (Some(Frame::Body(blocks)), true, None) => Ok(Doc { blocks }),
            _ => Err(Error::Truncated),
        }
    }

    fn count_cell(&mut self) -> Result<(), Error> {
        self.cells += 1;
        if self.cells > self.limits.max_cells {
            return Err(Error::TooBig("cells"));
        }
        Ok(())
    }

    /// Where a block goes: the body or a cell, and not inside a paragraph.
    fn blocks(&mut self) -> Result<&mut Vec<Block>, Error> {
        // `end_para` takes the paragraph before it files it, so one still open
        // here means a table or paragraph inside it.
        if self.para.is_some() {
            return Err(Error::Malformed("a block inside a paragraph"));
        }
        match self.frames.last_mut() {
            Some(Frame::Body(blocks) | Frame::Cell(blocks)) => Ok(blocks),
            _ => Err(Error::Malformed("a block outside the body or a cell")),
        }
    }
}
