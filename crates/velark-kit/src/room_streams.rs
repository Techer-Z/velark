//! A client's outgoing streams that should come back with a room.
use crate::{Error, Event, MemberId, Node, Room, Stream, StreamError, StreamKind};
use std::pin::Pin;

type Opened = Result<(MemberId, Vec<Stream>), StreamError>;
// Only polled through &mut self. Keep RoomStreams shareable for readers of current().
type Opening = tokio::sync::Mutex<Pin<Box<dyn Future<Output = (Room, u64, Opened)> + Send>>>;

/// A client membership and its outgoing streams. Use [`Self::next`] for every event
/// of this node to keep them current, including after a lost connection.
pub struct RoomStreams {
    room: Room,
    kinds: Vec<StreamKind>,
    opened: Opened,
    opening: Option<Opening>,
}

impl Room {
    /// Open these streams now and on each rejoin. Clients only. Dropping the group
    /// closes its streams and leaves the membership alone.
    pub async fn open_streams(&self, kinds: &[StreamKind]) -> Result<RoomStreams, StreamError> {
        let opened = open(self, kinds).await?;
        Ok(RoomStreams {
            room: self.clone(),
            kinds: kinds.to_vec(),
            opened: Ok(opened),
            opening: None,
        })
    }
}

async fn open(room: &Room, kinds: &[StreamKind]) -> Opened {
    let me = room.me().await.map_err(|_| StreamError::Closed)?;
    let mut streams = Vec::new();
    for &kind in kinds {
        streams.push(room.open_stream(kind).await?);
    }
    Ok((me, streams))
}

impl RoomStreams {
    /// The latest room, even if opening its streams failed.
    pub fn room(&self) -> &Room {
        &self.room
    }

    /// Our member id and the streams in the order requested. Closed while disconnected.
    /// If any open fails, the others close and this gives the error.
    pub fn current(&self) -> Result<(MemberId, &[Stream]), StreamError> {
        match &self.opened {
            Ok((me, streams)) => Ok((*me, streams)),
            Err(e) => Err(*e),
        }
    }

    /// Like [`Node::next`] on the node that joined this room. Before returning its
    /// [`Event::Rejoined`], refresh the room and try to open the streams again.
    /// Check [`Self::current`] for the result. Other rooms' events pass through.
    ///
    /// Safe in `tokio::select!`. If cancelled while opening, the next call finishes
    /// the same opens and gives back the same event.
    pub async fn next(&mut self, node: &mut Node) -> Result<Event, Error> {
        let opening = match &mut self.opening {
            Some(opening) => opening,
            None => match node.next().await? {
                Event::Rejoined { room, was } if was == self.room.number() => {
                    let kinds = self.kinds.clone();
                    self.opening.insert(Opening::new(Box::pin(async move {
                        let opened = open(&room, &kinds).await;
                        (room, was, opened)
                    })))
                }
                event => {
                    if matches!(event, Event::Disconnected { .. })
                        || matches!(&event, Event::Removed { room, .. } if room == &self.room)
                    {
                        self.opened = Err(StreamError::Closed);
                    }
                    return Ok(event);
                }
            },
        };
        let (room, was, opened) = opening.get_mut().await;
        self.opening = None;
        self.room = room.clone();
        self.opened = opened;
        Ok(Event::Rejoined { room, was })
    }
}
