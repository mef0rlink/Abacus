import Foundation

/// A category definition. Categories are optional and may be renamed or
/// soft-deleted; historical transactions keep the name they froze at write time
/// (architecture §6).
public struct CategoryDefinition: Sendable, Hashable, Codable, Identifiable {
    public let id: String
    public var name: String
    /// Optional SF Symbol name; never copied into transaction snapshots.
    public let icon: String?
    public let deletedAt: Date?

    public init(id: String, name: String, icon: String? = nil, deletedAt: Date? = nil) throws {
        guard !id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "category.id") }
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw LedgerInputViolation.emptyName(field: "category.name")
        }
        self.id = id
        self.name = name
        self.icon = icon
        self.deletedAt = deletedAt
    }

    /// Freezes the current name into a transaction-owned snapshot. The icon is
    /// deliberately not part of the snapshot: history keeps names, not icons.
    public func snapshot() -> CategorySnapshot {
        CategorySnapshot(categoryID: id, name: name)
    }

    /// `true` once the definition is soft-deleted. Historical transactions keep
    /// their frozen snapshot and stay readable.
    public var isDeleted: Bool { deletedAt != nil }
}
