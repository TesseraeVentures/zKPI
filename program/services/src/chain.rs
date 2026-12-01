//! The chain as a service sees it: accounts to read, transactions to send, and the history of
//! an address. Solana's RPC is one ([`crate::rpc::Rpc`]). The tests' SVM in process is another.

use solana_address::Address;
use solana_hash::Hash;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_message::Message;
use solana_signer::Signer;
use solana_transaction::Transaction;

use crate::Res;

/// The most bytes one transaction may be on the wire.
pub const PACKET_BYTES: usize = 1_232;

/// An account as the chain holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub lamports: u64,
    pub owner: Address,
    pub data: Vec<u8>,
}

/// A transaction as the chain holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landed {
    pub signature: String,
    pub slot: u64,
    /// The chain's error, if the transaction failed. A failed transaction changed nothing.
    pub error: Option<String>,
    pub logs: Vec<String>,
}

impl Landed {
    /// The transaction, or why the chain refused it.
    pub fn ok(self) -> Res<Landed> {
        match &self.error {
            None => Ok(self),
            Some(error) => Err(format!("the chain refused it: {error}")),
        }
    }
}

pub trait Chain {
    fn slot(&mut self) -> Res<u64>;

    fn account(&mut self, address: &Address) -> Res<Option<Account>>;

    /// Several accounts at once, in the order asked for. A chain that can answers in one
    /// request.
    fn accounts(&mut self, addresses: &[Address]) -> Res<Vec<Option<Account>>> {
        addresses
            .iter()
            .map(|address| self.account(address))
            .collect()
    }

    /// Every account of `program` of one kind: those whose data is `len` bytes long and opens
    /// with `head`.
    fn program_accounts(
        &mut self,
        program: &Address,
        head: &[u8],
        len: usize,
    ) -> Res<Vec<(Address, Vec<u8>)>>;

    /// Every account `program` owns, of every kind, in one request and as of one slot.
    fn owned(&mut self, program: &Address) -> Res<Vec<(Address, Vec<u8>)>>;

    /// The newest transaction that names `address`, by its signature, or none. A failed
    /// transaction counts. It is one small request, and it is how a service that has read
    /// the chain learns whether it must read it again: nothing an address's program holds
    /// changes without a transaction that names it.
    fn newest(&mut self, address: &Address) -> Res<Option<String>>;

    /// The token accounts of `mint` that hold for `owner`.
    fn token_accounts(&mut self, owner: &Address, mint: &Address) -> Res<Vec<Address>>;

    /// A recent blockhash, for a transaction made now.
    fn blockhash(&mut self) -> Res<Hash>;

    /// Hand the chain a signed transaction and do not wait for its answer. The signature it
    /// will be known by is returned, and [`Chain::transaction`] has the answer once there is
    /// one.
    fn post(&mut self, transaction: &Transaction) -> Res<String>;

    /// Hand the chain a signed transaction and wait for its answer. A transaction the chain
    /// ran and refused comes back with its error and its logs. One it ran may come back
    /// without its logs: [`Chain::transaction`] has them. `Err` is for one that never got an
    /// answer.
    fn submit(&mut self, transaction: &Transaction) -> Res<Landed>;

    /// Send one transaction and wait for the chain's answer. `payer` pays the fee and signs,
    /// with `signers` beside it. A transaction the chain ran and refused comes back with its
    /// error. `Err` is for one that never got an answer.
    fn send(
        &mut self,
        instructions: &[Instruction],
        payer: &Keypair,
        signers: &[&Keypair],
    ) -> Res<Landed> {
        let message = Message::new(instructions, Some(&payer.pubkey()));
        let transaction = Transaction::new(&signing(payer, signers), message, self.blockhash()?);
        self.submit(&transaction)
    }

    /// Send several transactions that do not depend on one another, and wait for the chain's
    /// answer to each. The answers are in the order given. One the chain ran and refused
    /// comes back with its error, and `Err` is for one that never got an answer. A chain may
    /// send them in a row and wait for them together, so nothing may be assumed of the order
    /// they land in.
    fn send_each(
        &mut self,
        batches: &[Vec<Instruction>],
        payer: &Keypair,
        signers: &[&Keypair],
    ) -> Vec<Res<Landed>> {
        batches
            .iter()
            .map(|instructions| self.send(instructions, payer, signers))
            .collect()
    }

    /// The transactions that name `address` in slot `from` or later: each one's signature
    /// and slot, the oldest slot first. A failed transaction is among them. The order within
    /// one slot is the chain's own, and not always the order they ran in, so a reader keeps
    /// the signatures it has dealt with and does not count on "everything after this one".
    fn mentions(&mut self, address: &Address, from: u64) -> Res<Vec<(String, u64)>>;

    /// A transaction by its signature, once the chain holds it.
    fn transaction(&mut self, signature: &str) -> Res<Option<Landed>>;

    /// Which of these transactions the chain has confirmed, in the order asked for. A chain
    /// that can answers in one small request, which is how several that were sent are waited
    /// for. One it has confirmed is then read with [`Chain::transaction`] for what it did.
    fn confirmed(&mut self, signatures: &[String]) -> Res<Vec<bool>> {
        signatures
            .iter()
            .map(|signature| self.transaction(signature).map(|found| found.is_some()))
            .collect()
    }
}

/// A length as Solana writes one at the head of a list: seven bits a byte, low bits first.
fn short_len(mut len: usize, out: &mut Vec<u8>) {
    loop {
        let low = (len & 0x7f) as u8;
        len >>= 7;
        if len == 0 {
            out.push(low);
            return;
        }
        out.push(low | 0x80);
    }
}

/// A signed transaction as it goes on the wire: its signatures, then its message.
pub fn wire(transaction: &Transaction) -> Vec<u8> {
    let message = transaction.message_data();
    let mut out = Vec::with_capacity(1 + 64 * transaction.signatures.len() + message.len());
    short_len(transaction.signatures.len(), &mut out);
    for signature in &transaction.signatures {
        out.extend_from_slice(signature.as_ref());
    }
    out.extend_from_slice(&message);
    out
}

/// How many bytes these instructions would be on the wire, signed by `signers` keys in all.
/// A blockhash's value does not change the size.
pub fn wire_len(instructions: &[Instruction], payer: &Address, signers: usize) -> usize {
    let message = Message::new(instructions, Some(payer));
    let mut len = Vec::new();
    short_len(signers, &mut len);
    len.len() + 64 * signers + message.serialize().len()
}

/// The keys that sign a transaction, the payer first and none twice.
pub fn signing<'a>(payer: &'a Keypair, signers: &[&'a Keypair]) -> Vec<&'a Keypair> {
    let mut all = vec![payer];
    for signer in signers {
        if all.iter().all(|have| have.pubkey() != signer.pubkey()) {
            all.push(signer);
        }
    }
    all
}

/// Instructions packed into as few transactions as hold them, in order, none split. Each
/// transaction is signed by `signers` keys. An instruction too large for a transaction of its
/// own is an error.
pub fn pack(
    instructions: Vec<Instruction>,
    payer: &Address,
    signers: usize,
) -> Res<Vec<Vec<Instruction>>> {
    let mut out: Vec<Vec<Instruction>> = Vec::new();
    for instruction in instructions {
        if let Some(last) = out.last_mut() {
            last.push(instruction);
            if wire_len(last, payer, signers) <= PACKET_BYTES {
                continue;
            }
            let instruction = last.pop().expect("just pushed");
            out.push(vec![instruction]);
        } else {
            out.push(vec![instruction]);
        }
        let alone = out.last().expect("just pushed");
        if wire_len(alone, payer, signers) > PACKET_BYTES {
            return Err(format!(
                "one instruction is {} bytes on the wire, more than a transaction holds",
                wire_len(alone, payer, signers)
            ));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use solana_instruction::AccountMeta;

    fn instruction(accounts: usize, data: usize) -> Instruction {
        Instruction {
            program_id: Address::new_from_array([9; 32]),
            accounts: (0..accounts)
                .map(|n| AccountMeta::new(Address::new_from_array([n as u8 + 10; 32]), false))
                .collect(),
            data: vec![0; data],
        }
    }

    #[test]
    fn a_length_is_seven_bits_a_byte() {
        for (len, bytes) in [
            (0usize, vec![0u8]),
            (1, vec![1]),
            (127, vec![0x7f]),
            (128, vec![0x80, 1]),
            (300, vec![0xac, 2]),
            (16_384, vec![0x80, 0x80, 1]),
        ] {
            let mut out = Vec::new();
            short_len(len, &mut out);
            assert_eq!(out, bytes, "{len}");
        }
    }

    #[test]
    fn a_signed_transaction_is_its_signatures_then_its_message() {
        let payer = Keypair::new();
        let ix = instruction(3, 40);
        let message = Message::new(std::slice::from_ref(&ix), Some(&payer.pubkey()));
        let transaction = Transaction::new(&[&payer], message.clone(), Default::default());
        let bytes = wire(&transaction);
        assert_eq!(bytes[0], 1);
        assert_eq!(&bytes[1..65], transaction.signatures[0].as_ref());
        assert_eq!(&bytes[65..], message.serialize().as_slice());
        assert_eq!(bytes.len(), wire_len(&[ix], &payer.pubkey(), 1));
    }

    #[test]
    fn instructions_are_packed_in_order_and_never_split() {
        let payer = Address::new_from_array([1; 32]);
        // each is about 300 bytes with its own accounts: three fit a transaction, not four
        let many: Vec<Instruction> = (0..10)
            .map(|n| {
                let mut ix = instruction(0, 150);
                ix.accounts = (0..4)
                    .map(|k| {
                        AccountMeta::new(Address::new_from_array([n as u8 * 5 + k + 20; 32]), false)
                    })
                    .collect();
                ix.data[0] = n as u8;
                ix
            })
            .collect();
        let packed = pack(many.clone(), &payer, 1).unwrap();
        assert!(packed.len() > 1 && packed.len() < 10);
        assert!(packed
            .iter()
            .all(|batch| wire_len(batch, &payer, 1) <= PACKET_BYTES));
        let flat: Vec<Instruction> = packed.into_iter().flatten().collect();
        assert_eq!(flat, many);
        // one that no transaction holds is refused, and nothing is packed
        assert!(pack(vec![instruction(2, 1_300)], &payer, 1).is_err());
        assert!(pack(Vec::new(), &payer, 1).unwrap().is_empty());
    }

    #[test]
    fn a_key_signs_once() {
        let (payer, other) = (Keypair::new(), Keypair::new());
        assert_eq!(signing(&payer, &[&payer, &other, &other]).len(), 2);
        assert_eq!(signing(&payer, &[]).len(), 1);
    }
}
